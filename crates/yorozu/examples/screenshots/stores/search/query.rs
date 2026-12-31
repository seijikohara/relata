//! The conditions and the orders that the sample server knows.

use std::cmp::Ordering;

use yorozu_core::Data;

use super::answers::{Answer, object};

/// The names of the conditions.
const NAMES: [&str; 9] = [
    "bool",
    "exists",
    "ids",
    "match",
    "match_all",
    "match_phrase",
    "query_string",
    "range",
    "term",
];
/// The fields that identify a document.
const ADDRESS: [&str; 3] = ["_index", "_id", "_routing"];
/// Another form of a field with words, which can have an order.
const OTHER_FORM: &str = ".raw";

/// A stored document with its address.
#[derive(Clone)]
pub struct Hit {
    pub index: String,
    pub id: String,
    pub routing: Option<String>,
    /// The number of the last change in the index.
    pub number: usize,
    pub content: Data,
}

impl Hit {
    /// Writes the document as a part of an answer.
    pub fn to_data(&self) -> Data {
        let mut hit = object([
            ("_index", Data::text(&self.index)),
            ("_id", Data::text(&self.id)),
            ("_seq_no", Data::integer(self.number as i64)),
            ("_primary_term", Data::integer(1)),
            ("_source", self.content.clone()),
        ]);
        if let (Data::Object(fields), Some(routing)) = (&mut hit, &self.routing) {
            fields.push(("_routing".to_owned(), Data::text(routing)));
        }
        hit
    }

    /// Returns the values of a field. A list in the document gives several ones.
    fn values(&self, name: &str) -> Vec<Data> {
        match name {
            "_index" => return vec![Data::text(&self.index)],
            "_id" => return vec![Data::text(&self.id)],
            "_routing" => return self.routing.iter().map(Data::text).collect(),
            _ => {}
        }
        let mut values = Vec::new();
        collect(
            &self.content,
            name.trim_end_matches(OTHER_FORM),
            &mut values,
        );
        values
    }
}

fn collect(value: &Data, path: &str, values: &mut Vec<Data>) {
    match value {
        Data::Array(parts) => parts.iter().for_each(|part| collect(part, path, values)),
        Data::Null => {}
        value if path.is_empty() => values.push(value.clone()),
        value => {
            let (name, rest) = path.split_once('.').unwrap_or((path, ""));
            if let Some(value) = value.get(name) {
                collect(value, rest, values);
            }
        }
    }
}

/// Checks the names in a condition. `body` is the text of the request.
pub fn check(query: &Data, body: &str) -> Result<(), Answer> {
    for (name, rules) in query.fields().into_iter().flatten() {
        if !NAMES.contains(&name.as_str()) {
            let position = body.find(&format!("\"{name}\"")).unwrap_or_default();
            let before = &body[..position];
            let line = before.matches('\n').count() + 1;
            let column = position - before.rfind('\n').map_or(0, |end| end + 1) + 1;
            let place = [
                ("line", Data::integer(line as i64)),
                ("col", Data::integer(column as i64)),
            ];
            let reason = format!("unknown query [{name}]");
            return Err(Answer::error(400, "parsing_exception", &reason, &place));
        }
        if name == "bool" {
            for (_, part) in rules.fields().into_iter().flatten() {
                parts(part).iter().try_for_each(|part| check(part, body))?;
            }
        }
    }
    Ok(())
}

/// Returns the conditions of a part, which can be a list or one condition.
fn parts(part: &Data) -> &[Data] {
    match part {
        Data::Array(parts) => parts,
        part => std::slice::from_ref(part),
    }
}

/// Returns whether a document meets a condition with known names.
pub fn accepts(query: &Data, hit: &Hit) -> Result<bool, Answer> {
    let Some((name, rules)) = query.fields().and_then(|fields| fields.first()) else {
        return Ok(true);
    };
    let field = rules.fields().and_then(|fields| fields.first());
    Ok(match (name.as_str(), field) {
        ("bool", _) => {
            for (kind, part) in rules.fields().into_iter().flatten() {
                for part in parts(part) {
                    if accepts(part, hit)? == (kind == "must_not") {
                        return Ok(false);
                    }
                }
            }
            true
        }
        ("exists", _) => {
            let name = rules.get("field").and_then(Data::as_text);
            !hit.values(name.unwrap_or_default()).is_empty()
        }
        ("ids", _) => {
            let ids = rules.get("values").map(parts).unwrap_or_default();
            ids.iter().any(|id| id.as_text() == Some(&hit.id))
        }
        ("query_string", _) => {
            let text = rules.get("query").and_then(Data::as_text);
            fits_text(text.unwrap_or_default(), hit)?
        }
        ("range", Some((name, limits))) => {
            let limits = limits.fields().into_iter().flatten();
            let values = hit.values(name);
            values.iter().any(|value| {
                let mut limits = limits.clone();
                limits.all(|(sign, limit)| is_in_order(value, sign, &plain(limit)))
            })
        }
        ("term" | "match" | "match_phrase", Some((name, rule))) => {
            let expected = rule.get("value").or(rule.get("query")).unwrap_or(rule);
            let expected = plain(expected);
            let values = hit.values(name);
            let mut values = values.iter();
            // The server does not separate the words of an address.
            if ADDRESS.contains(&name.as_str()) {
                values.any(|value| plain(value) == expected)
            } else {
                values.any(|value| has_text(value, &expected))
            }
        }
        _ => true,
    })
}

/// Reads a condition such as `status:open AND total:>100`.
fn fits_text(text: &str, hit: &Hit) -> Result<bool, Answer> {
    for part in text.split(" AND ").map(str::trim) {
        if part.is_empty() || part == "AND" {
            return Err(Answer::failed_search(
                &hit.index,
                &format!("Failed to parse query [{text}]"),
                &format!("Cannot parse '{text}'"),
            ));
        }
        let fits = match part.split_once(':') {
            Some(("*", "*")) => true,
            Some((name, rule)) => {
                let signs = [(">=", "gte"), ("<=", "lte"), (">", "gt"), ("<", "lt")];
                let sign = signs
                    .iter()
                    .find_map(|(sign, name)| Some((rule.strip_prefix(sign)?, *name)));
                let values = hit.values(name);
                values.iter().any(|value| match sign {
                    Some((limit, sign)) => is_in_order(value, sign, limit),
                    None => has_text(value, rule.trim_matches('"')),
                })
            }
            None => has_text(&hit.content, part.trim_matches('"')),
        };
        if !fits {
            return Ok(false);
        }
    }
    Ok(true)
}

fn plain(value: &Data) -> String {
    value
        .as_text()
        .map_or_else(|| value.to_text(), str::to_owned)
}

/// Returns whether a value is a text, or contains its words next to each other.
fn has_text(value: &Data, text: &str) -> bool {
    match value {
        Data::Object(fields) => fields.iter().any(|(_, value)| has_text(value, text)),
        Data::Array(parts) => parts.iter().any(|value| has_text(value, text)),
        Data::Text(value) => {
            let words = |text: &str| {
                let words = text.split(|part: char| !part.is_alphanumeric());
                let words = words.filter(|word| !word.is_empty());
                words.map(str::to_lowercase).collect::<Vec<_>>()
            };
            let (value, text) = (words(value), words(text));
            !text.is_empty() && value.windows(text.len()).any(|part| part == text)
        }
        value => match (number(value), text.parse::<f64>()) {
            (Some(value), Ok(expected)) => value.total_cmp(&expected).is_eq(),
            _ => value.to_text() == text,
        },
    }
}

fn number(value: &Data) -> Option<f64> {
    match value {
        Data::Number(text) => text.parse().ok(),
        _ => None,
    }
}

fn is_in_order(value: &Data, sign: &str, limit: &str) -> bool {
    let order = match (number(value), limit.parse::<f64>()) {
        (Some(value), Ok(limit)) => value.total_cmp(&limit),
        (None, _) => plain(value).as_str().cmp(limit),
        _ => return false,
    };
    match sign {
        "gt" => order.is_gt(),
        "gte" => order.is_ge(),
        "lt" => order.is_lt(),
        "lte" => order.is_le(),
        // Another rule, such as the format of a date.
        _ => true,
    }
}

/// Orders the documents, and returns the values of the order for each one. The position in the
/// index is the last value, so every document has another one.
pub fn sort(hits: Vec<Hit>, rules: &[Data]) -> Vec<(Hit, Vec<Data>)> {
    let rules = rules.iter().filter_map(|rule| match rule {
        Data::Text(name) => Some((name.as_str(), false)),
        rule => {
            let (name, rule) = rule.fields()?.first()?;
            let order = rule.get("order").unwrap_or(rule);
            Some((name.as_str(), order.as_text() == Some("desc")))
        }
    });
    let is_field = |name: &str| !matches!(name, "_shard_doc" | "_doc" | "_score");
    let rules: Vec<(&str, bool)> = rules.filter(|(name, _)| is_field(name)).collect();
    let hits = hits.into_iter().enumerate();
    let mut hits: Vec<(Hit, Vec<Data>)> = hits
        .map(|(position, hit)| {
            let fields = rules.iter().map(|(name, _)| {
                let values = hit.values(name);
                values.into_iter().next().unwrap_or(Data::Null)
            });
            let position = Data::integer(position as i64);
            let values = fields.chain([position]).collect();
            (hit, values)
        })
        .collect();
    hits.sort_by(|(_, left), (_, right)| {
        let pairs = left.iter().zip(right).zip(&rules);
        let mut orders = pairs.map(|((left, right), (_, is_descending))| {
            match (left == &Data::Null, right == &Data::Null) {
                (false, false) if *is_descending => compare(right, left),
                (false, false) => compare(left, right),
                // A document without the value comes last in both orders.
                (is_left_missing, is_right_missing) => is_left_missing.cmp(&is_right_missing),
            }
        });
        orders
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    });
    hits
}

fn compare(left: &Data, right: &Data) -> Ordering {
    match (number(left), number(right)) {
        (Some(left), Some(right)) => left.total_cmp(&right),
        _ => plain(left).cmp(&plain(right)),
    }
}
