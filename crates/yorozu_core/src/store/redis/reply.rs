//! The answers of a server as values for the screen.

use redis::Value;

use super::words::{Word, escape};
use crate::{Data, Reply};

/// The names of the columns for named values.
const PAIRS: [&str; 2] = ["Field", "Value"];
/// The names of the columns for the elements of a sorted set.
const SCORES: [&str; 2] = ["Member", "Score"];
/// The names of the columns for a list.
const ITEMS: [&str; 2] = ["#", "Value"];
/// The type of bytes that are not a text. The argument has the escapes of `redis-cli`.
const BYTES: &str = "Bytes";
/// The type of an error in a list of answers.
pub(super) const ERROR: &str = "Error";

/// Returns the text of an answer, or `None` for another type.
pub(super) fn text(value: &Value) -> Option<String> {
    match value {
        Value::BulkString(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
        Value::SimpleString(text) | Value::VerbatimString { text, .. } => Some(text.clone()),
        Value::Okay => Some("OK".to_owned()),
        _ => None,
    }
}

/// Returns the bytes of an answer, or `None` for another type.
pub(super) fn bytes(value: Value) -> Option<Vec<u8>> {
    match value {
        Value::BulkString(bytes) => Some(bytes),
        Value::SimpleString(text) | Value::VerbatimString { text, .. } => Some(text.into_bytes()),
        _ => None,
    }
}

/// Returns the number of an answer.
pub(super) fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Int(number) => Some(*number),
        value => text(value)?.parse().ok(),
    }
}

/// Returns the number of an answer if it is not negative.
pub(super) fn natural(value: &Value) -> Option<u64> {
    integer(value)?.try_into().ok()
}

/// Returns the elements of an answer. Another type has none.
pub(super) fn items(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) | Value::Set(items) => items,
        Value::Map(pairs) => pairs
            .into_iter()
            .flat_map(|(name, value)| [name, value])
            .collect(),
        _ => Vec::new(),
    }
}

/// Returns named values. RESP2 has a list with names and values in turn.
pub(super) fn pairs(value: Value) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut items = items(value).into_iter();
    let mut pairs = Vec::new();
    while let (Some(name), Some(value)) = (items.next(), items.next()) {
        if let (Some(name), Some(value)) = (bytes(name), bytes(value)) {
            pairs.push((name, value));
        }
    }
    pairs
}

/// Writes the number of a sorted set in the shortest form that keeps the value. The
/// commands of the server accept the text.
pub(super) fn score(number: f64) -> String {
    // The normal form of a very large number has hundreds of digits.
    let (plain, short) = (number.to_string(), format!("{number:e}"));
    if short.len() < plain.len() {
        short
    } else {
        plain
    }
}

/// Converts an answer to one value.
pub(super) fn data(value: Value) -> Data {
    match value {
        Value::Nil => Data::Null,
        Value::Int(number) => Data::integer(number),
        Value::BulkString(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Data::Text(text),
            Err(error) => Data::typed(BYTES, [Data::text(escape(error.as_bytes()))]),
        },
        Value::SimpleString(text) | Value::VerbatimString { text, .. } => Data::Text(text),
        Value::Okay => Data::text("OK"),
        Value::Array(items) | Value::Set(items) => {
            Data::Array(items.into_iter().map(data).collect())
        }
        Value::Map(pairs) => object(pairs),
        Value::Attribute { data: value, .. } => data(*value),
        Value::Double(number) => Data::Number(double(number)),
        Value::Boolean(value) => Data::Bool(value),
        Value::BigNumber(digits) => Data::Number(String::from_utf8_lossy(&digits).into_owned()),
        Value::Push { data: items, .. } => Data::Array(items.into_iter().map(data).collect()),
        Value::ServerError(error) => Data::typed(ERROR, [Data::Text(error_text(&error))]),
        // The crate can add a type.
        value => Data::text(format!("{value:?}")),
    }
}

/// Returns the code and the text of an error.
pub(super) fn error_text(error: &redis::ServerError) -> String {
    let detail = error.details().unwrap_or_default();
    format!("{} {detail}", error.code())
}

/// Converts named values. Names that are not texts stay in a list of pairs.
fn object(pairs: Vec<(Value, Value)>) -> Data {
    let mut fields = Vec::with_capacity(pairs.len());
    for (name, value) in pairs {
        fields.push((data(name), data(value)));
    }
    if fields.iter().all(|(name, _)| name.as_text().is_some()) {
        let fields = fields.into_iter().filter_map(|(name, value)| match name {
            Data::Text(name) => Some((name, value)),
            _ => None,
        });
        return Data::Object(fields.collect());
    }
    let pairs = fields.into_iter();
    Data::Array(
        pairs
            .map(|(name, value)| Data::Array(vec![name, value]))
            .collect(),
    )
}

/// Writes a number of the protocol. The text shows that the number is not an integer.
fn double(number: f64) -> String {
    if number.is_nan() {
        "NaN".to_owned()
    } else if number.is_infinite() {
        let sign = if number < 0.0 { "-" } else { "" };
        format!("{sign}Infinity")
    } else {
        format!("{number:?}")
    }
}

/// Converts the answer of a command to the parts of a result. A list with only simple
/// values becomes a table.
pub(super) fn replies(value: Value, words: &[Word], limit: usize) -> Vec<Reply> {
    let is_nested = |value: &Value| {
        matches!(
            value,
            Value::Array(_) | Value::Set(_) | Value::Map(_) | Value::Push { .. }
        )
    };
    match value {
        Value::Okay => vec![Reply::Message("OK".to_owned())],
        Value::Map(pairs) => {
            let pairs = pairs.into_iter();
            let rows = pairs.map(|(name, value)| vec![data(name), data(value)]);
            table(PAIRS, rows, limit)
        }
        Value::Array(items) if has_pairs(words) && items.len().is_multiple_of(2) => {
            let columns = if has_scores(words) { SCORES } else { PAIRS };
            if items.iter().any(is_nested) {
                return scores(items, limit);
            }
            let mut items = items.into_iter().map(data);
            let rows = std::iter::from_fn(|| Some(vec![items.next()?, items.next()?]));
            table(columns, rows, limit)
        }
        Value::Array(items) if items.iter().any(is_nested) => scores(items, limit),
        Value::Array(items) | Value::Set(items) => {
            let items = items.into_iter().enumerate();
            let rows = items.map(|(index, item)| {
                let number = i128::try_from(index + 1).unwrap_or(i128::MAX);
                vec![Data::Number(number.to_string()), data(item)]
            });
            table(ITEMS, rows, limit)
        }
        value => vec![Reply::Value(data(value))],
    }
}

/// Converts a list with lists. RESP3 has a list with a member and a number for each
/// element of a sorted set.
fn scores(items: Vec<Value>, limit: usize) -> Vec<Reply> {
    let is_score = |item: &Value| {
        matches!(item, Value::Array(pair)
            if matches!(pair.as_slice(), [Value::BulkString(_), Value::Double(_)]))
    };
    if !items.iter().all(is_score) {
        return vec![Reply::Value(data(Value::Array(items)))];
    }
    let rows = items.into_iter().map(|item| match data(item) {
        Data::Array(pair) => pair,
        other => vec![other, Data::Null],
    });
    table(SCORES, rows, limit)
}

/// Creates a table with not more rows than the limit.
pub(super) fn table<const N: usize>(
    columns: [&str; N],
    rows: impl Iterator<Item = Vec<Data>>,
    limit: usize,
) -> Vec<Reply> {
    let mut rows = rows.fuse();
    let first: Vec<Vec<Data>> = rows.by_ref().take(limit).collect();
    let is_truncated = rows.next().is_some();
    let columns: Vec<String> = columns.into_iter().map(str::to_owned).collect();
    let table = Reply::Rows {
        columns: columns.into(),
        rows: first,
    };
    if is_truncated {
        vec![table, Reply::Truncated]
    } else {
        vec![table]
    }
}

/// Returns whether the answer of a command has names and values in turn. RESP2 does not
/// show the difference to a list.
fn has_pairs(words: &[Word]) -> bool {
    match words {
        [name, ..] if name.is("hgetall") => true,
        [name, part, ..] if name.is("config") && part.is("get") => true,
        [name, .., last] if name.is("hrandfield") && last.is("withvalues") => true,
        words => has_scores(words),
    }
}

fn has_scores(words: &[Word]) -> bool {
    let has = |keyword: &str| words.iter().skip(2).any(|word| word.is(keyword));
    words.first().is_some_and(|name| {
        name.is("zpopmin")
            || name.is("zpopmax")
            || (name.bytes.first().is_some_and(|byte| b"zZ".contains(byte)) && has("withscores"))
    })
}

#[cfg(test)]
mod tests;
