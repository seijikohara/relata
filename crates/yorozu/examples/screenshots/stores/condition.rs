//! Compares values, reads the conditions of MongoDB, and selects the documents of a page.

use std::cmp::Ordering;

use yorozu_core::{
    Data, Direction, Document, DocumentPage, DocumentQuery, Error, Fields, Mark, SyntaxProblem,
    field,
};

use super::ELAPSED;

/// The types of MongoDB for numbers that do not look like a JSON number.
const NUMBER_TYPES: [&str; 2] = ["NumberDecimal", "NumberLong"];

/// Returns a number for a comparison. The numbers of the shop have few digits, so a
/// floating-point number is exact enough.
fn number(data: &Data) -> Option<f64> {
    match data {
        Data::Number(text) => text.parse().ok(),
        Data::Typed(typed) if NUMBER_TYPES.contains(&typed.name.as_str()) => {
            match typed.arguments.as_slice() {
                [Data::Text(text) | Data::Number(text)] => text.parse().ok(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Returns the position of a type in the order of MongoDB.
fn rank(data: &Data) -> u8 {
    match data {
        Data::Null => 0,
        Data::Number(_) => 1,
        Data::Typed(_) if number(data).is_some() => 1,
        Data::Text(_) => 2,
        Data::Object(_) => 3,
        Data::Array(_) => 4,
        Data::Typed(typed) if typed.name == "ObjectId" => 5,
        Data::Bool(_) => 6,
        Data::Typed(_) => 7,
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => 8,
    }
}

/// Compares two values. All numbers have one order, and types have an order too.
pub fn compare(left: &Data, right: &Data) -> Ordering {
    let ranks = rank(left).cmp(&rank(right));
    ranks.then_with(|| match (left, right) {
        (Data::Text(left), Data::Text(right)) => left.cmp(right),
        (Data::Array(left), Data::Array(right)) => {
            let parts = left.iter().zip(right);
            let first = parts.map(|(left, right)| compare(left, right));
            first
                .into_iter()
                .find(|order| order.is_ne())
                .unwrap_or_else(|| left.len().cmp(&right.len()))
        }
        _ => match (number(left), number(right)) {
            (Some(left), Some(right)) => left.total_cmp(&right),
            // The texts of dates and identifiers have the order of the values.
            _ => left.to_text().cmp(&right.to_text()),
        },
    })
}

/// How a condition compares a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operator {
    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
}

impl Operator {
    /// Compares two values. An order exists only between values of the same type.
    pub fn accepts(self, value: &Data, limit: &Data) -> bool {
        let order = compare(value, limit);
        let is_ordered = rank(value) == rank(limit);
        match self {
            Self::Equal => order.is_eq(),
            Self::NotEqual => order.is_ne(),
            Self::Less => is_ordered && order.is_lt(),
            Self::LessOrEqual => is_ordered && order.is_le(),
            Self::Greater => is_ordered && order.is_gt(),
            Self::GreaterOrEqual => is_ordered && order.is_ge(),
        }
    }
}

/// The condition for a field of a document.
#[derive(Clone, Debug)]
pub struct Condition {
    field: String,
    operator: Operator,
    value: Data,
}

/// Reads the condition of a query, such as `status: "open", total: { $gt: 50 }`.
pub fn read(text: &str) -> Result<Vec<Condition>, SyntaxProblem> {
    conditions(&Data::parse_fields(text)?, text)
}

/// Reads conditions from the fields of a document. The text contains the document, and
/// gives the position of a problem.
pub fn conditions(fields: &Fields, text: &str) -> Result<Vec<Condition>, SyntaxProblem> {
    let mut conditions = Vec::new();
    for (name, value) in fields {
        if name.starts_with('$') {
            return Err(unknown(name, text));
        }
        let tests = match value {
            Data::Object(tests) if tests.iter().any(|(name, _)| name.starts_with('$')) => tests,
            value => {
                conditions.push(Condition {
                    field: name.clone(),
                    operator: Operator::Equal,
                    value: value.clone(),
                });
                continue;
            }
        };
        for (operator, value) in tests {
            conditions.push(Condition {
                field: name.clone(),
                operator: match operator.as_str() {
                    "$gt" => Operator::Greater,
                    "$lt" => Operator::Less,
                    _ => return Err(unknown(operator, text)),
                },
                value: value.clone(),
            });
        }
    }
    Ok(conditions)
}

fn unknown(name: &str, text: &str) -> SyntaxProblem {
    problem(
        format!("The operator {name} is unknown. Use $gt or $lt."),
        name,
        text,
    )
}

/// Creates a problem at the first position of a word.
pub fn problem(message: impl Into<String>, word: &str, text: &str) -> SyntaxProblem {
    let start = text.find(word).unwrap_or_default();
    SyntaxProblem {
        message: message.into(),
        range: start..start + word.len(),
    }
}

impl Condition {
    /// Returns whether a document fits. A list fits if the list or one element fits.
    pub fn accepts(&self, document: &Data) -> bool {
        let mut values = Vec::new();
        collect(document, &self.field, &mut values);
        if values.is_empty() {
            return self.operator.accepts(&Data::Null, &self.value);
        }
        values
            .iter()
            .any(|value| self.operator.accepts(value, &self.value))
    }
}

/// Finds the values of a field such as `items.sku`.
fn collect<'a>(data: &'a Data, path: &str, values: &mut Vec<&'a Data>) {
    let (name, rest) = match path.split_once('.') {
        Some((name, rest)) => (name, Some(rest)),
        None => (path, None),
    };
    match data {
        Data::Array(parts) => parts.iter().for_each(|part| collect(part, path, values)),
        data => match (data.get(name), rest) {
            (Some(value), Some(rest)) => collect(value, rest, values),
            (Some(value), None) => {
                values.push(value);
                if let Data::Array(parts) = value {
                    values.extend(parts);
                }
            }
            (None, _) => {}
        },
    }
}

/// Returns the first value of a field, or null.
pub fn value(data: &Data, path: &str) -> Data {
    let mut values = Vec::new();
    collect(data, path, &mut values);
    values.first().map_or(Data::Null, |value| (*value).clone())
}

/// Where a missing value stands in an ascending order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    First,
    Last,
}

/// Sorts the documents, and returns the page after a mark. The mark contains the values
/// for the order, so another user can add and delete documents between two pages.
pub fn page(
    documents: impl Iterator<Item = Document>,
    query: &DocumentQuery,
    missing: Missing,
    after: Option<&Mark>,
) -> Result<DocumentPage, Error> {
    let after = after
        .map(|mark| Data::parse(&mark.0).map_err(Error::Syntax))
        .transpose()?;
    let mut keyed: Vec<(Data, Document)> = documents
        .map(|document| {
            let sort = query.sort.iter();
            let values = sort.map(|(name, _)| match document.value.fields() {
                // The name of a property can contain a dot.
                Some(fields) if missing == Missing::Last => {
                    field(fields, name).cloned().unwrap_or(Data::Null)
                }
                _ => value(&document.value, name),
            });
            let key = values.chain([document.id.clone()]).collect();
            (Data::Array(key), document)
        })
        .filter(|(key, _)| {
            let after = after.as_ref();
            after.is_none_or(|after| order(key, after, query, missing).is_gt())
        })
        .collect();
    keyed.sort_by(|(left, _), (right, _)| order(left, right, query, missing));
    let has_more = keyed.len() > query.page_size;
    keyed.truncate(query.page_size);
    let last = keyed.last().filter(|_| has_more);
    let next = last.map(|(key, _)| Mark(key.to_text()));
    Ok(DocumentPage {
        documents: keyed.into_iter().map(|(_, document)| document).collect(),
        next,
        elapsed: ELAPSED,
    })
}

/// Compares the values for the order of two documents.
fn order(left: &Data, right: &Data, query: &DocumentQuery, missing: Missing) -> Ordering {
    let (Data::Array(left), Data::Array(right)) = (left, right) else {
        return Ordering::Equal;
    };
    let directions = query.sort.iter().map(|(_, direction)| *direction);
    let directions = directions.chain([Direction::Ascending]);
    let parts = left.iter().zip(right).zip(directions);
    let orders = parts.map(|((left, right), direction)| {
        let order = match (left, right) {
            (Data::Null, Data::Null) => Ordering::Equal,
            (Data::Null, _) if missing == Missing::Last => Ordering::Greater,
            (_, Data::Null) if missing == Missing::Last => Ordering::Less,
            _ => compare(left, right),
        };
        match direction {
            Direction::Ascending => order,
            Direction::Descending => order.reverse(),
        }
    });
    orders
        .into_iter()
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}
