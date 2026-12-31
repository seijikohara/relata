//! Converts values between the typed JSON of the server, [`Data`], and Cypher.

use std::mem;

use serde_json::{Map, Value as Json, json};

use super::words::{quote, quote_text};
use crate::{Data, Error, Fields, Node, Relationship};

const TYPE: &str = "$type";
const VALUE: &str = "_value";
/// The types with one text in the JSON of the server, and their functions in Cypher.
/// Cypher has no function for bytes.
const TEXT_TYPES: [(&str, Option<&str>); 10] = [
    ("Base64", None),
    ("Date", Some("date")),
    ("Time", Some("time")),
    ("LocalTime", Some("localtime")),
    ("ZonedDateTime", Some("datetime")),
    ("OffsetDateTime", Some("datetime")),
    ("LocalDateTime", Some("localdatetime")),
    ("Duration", Some("duration")),
    ("Point", Some("point")),
    ("UUID", Some("uuid")),
];
const VECTOR: &str = "Vector";

/// Reads a value of the server. A plan also contains values without a type.
pub(super) fn read(json: Json) -> Data {
    match json {
        Json::Null => Data::Null,
        Json::Bool(value) => Data::Bool(value),
        Json::Number(number) => Data::Number(number.to_string()),
        Json::String(text) => Data::Text(text),
        Json::Array(parts) => Data::Array(parts.into_iter().map(read).collect()),
        Json::Object(mut fields) => match fields.get_mut(TYPE) {
            Some(Json::String(name)) => {
                let name = mem::take(name);
                read_typed(name, fields.remove(VALUE).unwrap_or_default())
            }
            // A map of the user can have a field with the same name.
            _ => Data::Object(read_fields(fields)),
        },
    }
}

fn read_typed(name: String, value: Json) -> Data {
    match (name.as_str(), value) {
        ("Integer" | "Float", Json::String(text)) => Data::Number(text),
        ("Node", Json::Object(mut parts)) => Data::Node(Box::new(Node {
            id: take_text(&mut parts, "_element_id"),
            labels: match parts.remove("_labels") {
                Some(Json::Array(labels)) => labels.into_iter().filter_map(into_text).collect(),
                _ => Vec::new(),
            },
            properties: take_properties(&mut parts),
        })),
        ("Relationship", Json::Object(mut parts)) => Data::Relationship(Box::new(Relationship {
            id: take_text(&mut parts, "_element_id"),
            kind: take_text(&mut parts, "_type"),
            start: take_text(&mut parts, "_start_node_element_id"),
            end: take_text(&mut parts, "_end_node_element_id"),
            properties: take_properties(&mut parts),
        })),
        ("Path", Json::Array(parts)) => Data::Path(parts.into_iter().map(read).collect()),
        (VECTOR, Json::Object(mut parts)) => {
            let kind = take_text(&mut parts, "coordinatesType");
            let coordinates = match parts.remove("coordinates") {
                Some(Json::Array(coordinates)) => coordinates,
                _ => Vec::new(),
            };
            let numbers = coordinates.into_iter().filter_map(into_text);
            let numbers = Data::Array(numbers.map(Data::Number).collect());
            Data::typed(VECTOR, [Data::Text(kind), numbers])
        }
        ("Null" | "Boolean" | "String" | "List" | "Map", value) => read(value),
        (_, value) => Data::typed(name, [read(value)]),
    }
}

/// Sorts the fields by name, because the database keeps no order.
fn read_fields(fields: Map<String, Json>) -> Fields {
    let mut fields: Fields = fields
        .into_iter()
        .map(|(name, value)| (name, read(value)))
        .collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    fields
}

fn take_properties(parts: &mut Map<String, Json>) -> Fields {
    match parts.remove("_properties") {
        Some(Json::Object(fields)) => read_fields(fields),
        _ => Fields::new(),
    }
}

fn take_text(parts: &mut Map<String, Json>, name: &str) -> String {
    parts.remove(name).and_then(into_text).unwrap_or_default()
}

fn into_text(json: Json) -> Option<String> {
    match json {
        Json::String(text) => Some(text),
        _ => None,
    }
}

/// Writes a value for the parameters of a statement.
pub(super) fn write(data: &Data) -> Result<Json, Error> {
    let typed = |name: &str, value: Json| Ok(json!({ TYPE: name, VALUE: value }));
    match data {
        Data::Null => typed("Null", Json::Null),
        Data::Bool(value) => typed("Boolean", json!(value)),
        Data::Number(text) => typed(number_type(text)?, json!(text)),
        Data::Text(text) => typed("String", json!(text)),
        Data::Array(parts) => {
            let parts: Result<Vec<Json>, Error> = parts.iter().map(write).collect();
            typed("List", Json::Array(parts?))
        }
        Data::Object(fields) => typed("Map", write_fields(fields)?),
        Data::Typed(value) => match special(&value.name, &value.arguments)? {
            Special::Text { name, text, .. } => typed(name, json!(text)),
            Special::Vector { kind, numbers } => typed(
                VECTOR,
                json!({ "coordinatesType": kind, "coordinates": numbers }),
            ),
        },
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => Err(Error::NotPossible(
            "A property cannot contain a part of the graph.".to_owned(),
        )),
    }
}

/// Writes named values as a JSON object without a type.
pub(super) fn write_fields(fields: &Fields) -> Result<Json, Error> {
    let fields = fields.iter();
    let fields: Result<Map<String, Json>, Error> = fields
        .map(|(name, value)| Ok((name.clone(), write(value)?)))
        .collect();
    Ok(Json::Object(fields?))
}

/// Writes a value in Cypher, for a text that the user can read and run.
pub(super) fn literal(data: &Data) -> Result<String, Error> {
    Ok(match data {
        Data::Null => "null".to_owned(),
        Data::Bool(value) => value.to_string(),
        Data::Number(text) => {
            number_type(text)?;
            text.clone()
        }
        Data::Text(text) => quote_text(text),
        Data::Array(parts) => {
            let parts: Result<Vec<String>, Error> = parts.iter().map(literal).collect();
            format!("[{}]", parts?.join(", "))
        }
        Data::Object(fields) => {
            let fields: Result<Vec<String>, Error> = fields
                .iter()
                .map(|(name, value)| Ok(format!("{}: {}", quote(name), literal(value)?)))
                .collect();
            format!("{{{}}}", fields?.join(", "))
        }
        Data::Typed(value) => match special(&value.name, &value.arguments)? {
            Special::Text {
                name: "Point",
                text,
                ..
            } => point(text)?,
            Special::Text { function, text, .. } => match function {
                Some(function) => format!("{function}({})", quote_text(text)),
                None => "$bytes".to_owned(),
            },
            Special::Vector { kind, numbers } => {
                format!(
                    "vector([{}], {}, {kind})",
                    numbers.join(", "),
                    numbers.len()
                )
            }
        },
        // The server gives the reason.
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => {
            return write(data).map(|_| String::new());
        }
    })
}

/// Writes the condition for a value, for example `n.day = date('2026-12-31')`. `target` is
/// an expression in Cypher. `None` means that the value does not exist.
///
/// Returns nothing if Cypher has no such condition, for example for bytes.
///
/// ```
/// use yorozu_core::{Data, store::neo4j::write_condition};
///
/// let day = Data::typed("Date", [Data::text("2026-12-31")]);
/// let condition = write_condition("n.day", Some(&day));
/// assert_eq!(condition.unwrap(), "n.day = date('2026-12-31')");
/// ```
#[must_use]
pub fn write_condition(target: &str, value: Option<&Data>) -> Option<String> {
    match value {
        None | Some(Data::Null) => Some(format!("{target} IS NULL")),
        // The number is different from itself.
        Some(Data::Number(number)) if number == "NaN" => Some(format!("{target} <> {target}")),
        Some(value) if has_equality(value) => Some(format!("{target} = {}", literal(value).ok()?)),
        Some(_) => None,
    }
}

/// Returns whether the literal of a value is equal to the value in the database.
fn has_equality(data: &Data) -> bool {
    match data {
        Data::Bool(_) | Data::Text(_) => true,
        Data::Number(number) => number != "NaN",
        Data::Array(parts) => parts.iter().all(has_equality),
        // The manual of Cypher defines an order for vectors, but no equality. Bytes have no
        // literal.
        Data::Typed(value) => matches!(
            special(&value.name, &value.arguments),
            Ok(Special::Text {
                function: Some(_),
                ..
            })
        ),
        // A property cannot contain the other values.
        _ => false,
    }
}

/// Returns the type of a number or of a list of numbers in Cypher. The operator `=` ignores
/// the type, so 1 is equal to 1.0.
pub(super) fn cypher_number_type(data: &Data) -> Option<String> {
    let name = |data: &Data| match data {
        Data::Number(text) => Some(format!(
            "{} NOT NULL",
            number_type(text).ok()?.to_uppercase()
        )),
        _ => None,
    };
    match data {
        // All values of a list in a property have the same type.
        Data::Array(parts) => Some(format!("LIST<{}> NOT NULL", name(parts.first()?)?)),
        data => name(data),
    }
}

/// Returns the type of a number, and checks that the server can store it.
fn number_type(text: &str) -> Result<&'static str, Error> {
    if text.parse::<i64>().is_ok() {
        return Ok("Integer");
    }
    let is_whole = text
        .trim_start_matches('-')
        .bytes()
        .all(|byte| byte.is_ascii_digit());
    let is_finite = text.parse::<f64>().is_ok_and(f64::is_finite);
    let has_name = matches!(text, "NaN" | "Infinity" | "-Infinity");
    if (is_finite && !is_whole) || has_name {
        return Ok("Float");
    }
    Err(Error::NotPossible(format!(
        "Neo4j cannot store the number {text}. An integer has at most 64 bits. Write another \
         number with a decimal point."
    )))
}

/// A value of a type that JSON does not have.
enum Special<'a> {
    Text {
        /// The name in the JSON of the server.
        name: &'static str,
        function: Option<&'static str>,
        text: &'a str,
    },
    Vector {
        kind: &'a str,
        numbers: Vec<&'a str>,
    },
}

/// Finds a type by its name in the JSON of the server or in Cypher, in any case.
fn special<'a>(name: &str, arguments: &'a [Data]) -> Result<Special<'a>, Error> {
    if name.eq_ignore_ascii_case(VECTOR) {
        if let [Data::Text(kind), Data::Array(parts)] = arguments {
            let numbers: Option<Vec<&str>> = parts
                .iter()
                .map(|part| match part {
                    Data::Number(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect();
            let is_name = kind.bytes().all(|byte| byte.is_ascii_alphanumeric());
            if let Some(numbers) = numbers.filter(|_| is_name) {
                return Ok(Special::Vector { kind, numbers });
            }
        }
        return Err(Error::NotPossible(
            "A vector needs a type and numbers, for example Vector(\"FLOAT32\", [1.5, 2.0])."
                .to_owned(),
        ));
    }
    let is_general = name.eq_ignore_ascii_case("DateTime");
    let found = TEXT_TYPES.iter().find(|(known, _)| {
        name.eq_ignore_ascii_case(known) || (is_general && *known == "OffsetDateTime")
    });
    let Some(&(known, function)) = found else {
        return Err(Error::NotPossible(format!(
            "Yorozu cannot send a value of the type {name} to Neo4j."
        )));
    };
    let [Data::Text(text)] = arguments else {
        return Err(Error::NotPossible(format!(
            "A value of the type {name} needs one text between the parentheses."
        )));
    };
    // The name of a time zone is between brackets.
    let name = if is_general && text.ends_with(']') {
        "ZonedDateTime"
    } else {
        known
    };
    Ok(Special::Text {
        name,
        function,
        text,
    })
}

/// Writes a point from a text such as `SRID=7203;POINT (1.2 3.4)`.
fn point(text: &str) -> Result<String, Error> {
    let parts = || {
        let (srid, rest) = text.strip_prefix("SRID=")?.split_once(';')?;
        let rest = rest.trim().strip_prefix("POINT")?.trim_start();
        let rest = rest.strip_prefix('Z').unwrap_or(rest).trim();
        let numbers = rest.strip_prefix('(')?.strip_suffix(')')?;
        let numbers: Vec<&str> = numbers.split_whitespace().collect();
        let is_valid = srid.parse::<u32>().is_ok()
            && matches!(numbers.len(), 2 | 3)
            && numbers.iter().all(|number| number.parse::<f64>().is_ok());
        is_valid.then_some((srid, numbers))
    };
    let Some((srid, numbers)) = parts() else {
        return Err(Error::NotPossible(
            "A point needs a text such as Point(\"SRID=7203;POINT (1.2 3.4)\").".to_owned(),
        ));
    };
    let numbers = ["x", "y", "z"].iter().zip(numbers);
    let numbers: String = numbers
        .map(|(name, number)| format!(", {name}: {number}"))
        .collect();
    Ok(format!("point({{srid: {srid}{numbers}}})"))
}

#[cfg(test)]
mod tests;
