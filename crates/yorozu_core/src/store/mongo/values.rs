//! Converts between the values of BSON and [`Data`].
//!
//! Each type of BSON has one form in [`Data`], and the conversion back gives the same
//! type. A number without a decimal point has 32 bits, and `NumberLong` has 64 bits.

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use mongodb::bson::{
    Binary, Bson, DateTime, Document, JavaScriptCodeWithScope, RawArray, RawBinaryRef, RawBson,
    RawBsonRef, RawDocument, RawDocumentBuf, Regex, Timestamp, Uuid,
    oid::ObjectId,
    raw::{CString, RawElement},
    spec::BinarySubtype,
};

use super::dates;
use crate::{Data, Error, Fields, SyntaxProblem, Typed};

/// The letters after a regular expression that MongoDB knows.
const PATTERN_FLAGS: &str = "imsux";
/// The types with a new value for each call without arguments.
const CREATED: [&str; 4] = ["Date", "ISODate", "ObjectId", "UUID"];
/// The bytes of a DBPointer before its text: the size of the document, the type, an
/// empty name, and the length of the text.
const POINTER_START: usize = 4 + 1 + 1 + 4;
/// The bytes of an ObjectId.
const ID_LENGTH: usize = 12;

/// Reads a document of the server.
pub(super) fn read_document(document: &RawDocument) -> Result<Data, Error> {
    read_fields(document).map(Data::Object).map_err(damaged)
}

/// Reads a value of a document of the server.
pub(super) fn read_value(value: RawBsonRef<'_>) -> Result<Data, Error> {
    read(value).map_err(damaged)
}

/// Reads a value that Yorozu created.
pub(super) fn from_bson(value: &Bson) -> Result<Data, Error> {
    let raw = RawBson::try_from(value.clone()).map_err(damaged)?;
    read_value(raw.as_raw_bson_ref())
}

/// Creates the document of a condition or of a change.
pub(super) fn to_document(fields: &Fields) -> Result<Document, String> {
    let mut document = Document::new();
    for (name, value) in fields {
        if name.contains('\0') {
            return Err("The name of a field cannot contain the character \\0.".to_owned());
        }
        if document.insert(name.clone(), to_bson(value)?).is_some() {
            return Err(format!("The field {name} occurs twice in a document."));
        }
    }
    Ok(document)
}

/// Reads the condition of a query. An empty text has no fields.
pub(super) fn read_condition(text: &str) -> Result<Document, SyntaxProblem> {
    to_document(&Data::parse_fields(text)?).map_err(|message| SyntaxProblem {
        message,
        range: 0..text.len(),
    })
}

/// Creates a value for the server.
pub(super) fn to_bson(data: &Data) -> Result<Bson, String> {
    Ok(match data {
        Data::Null => Bson::Null,
        Data::Bool(value) => Bson::Boolean(*value),
        Data::Number(text) => number(text)?,
        Data::Text(text) => Bson::String(text.clone()),
        Data::Array(parts) => {
            Bson::Array(parts.iter().map(to_bson).collect::<Result<Vec<_>, _>>()?)
        }
        Data::Object(fields) => Bson::Document(to_document(fields)?),
        Data::Typed(typed) => typed_value(typed)?,
        Data::Node(_) | Data::Relationship(_) | Data::Path(_) => {
            return Err("MongoDB cannot store a part of a graph.".to_owned());
        }
    })
}

/// Replaces each call that creates another value every time, such as `ObjectId()` or
/// `new Date()`, with its value.
pub(super) fn settle(data: Data) -> Result<Data, String> {
    let all = |parts: Vec<Data>| parts.into_iter().map(settle).collect::<Result<Vec<_>, _>>();
    Ok(match data {
        Data::Typed(typed) if typed.arguments.is_empty() && CREATED.contains(&&*typed.name) => {
            let value = typed_value(&typed)?;
            from_bson(&value).map_err(|error| error.to_string())?
        }
        Data::Typed(typed) => Data::typed(typed.name, all(typed.arguments)?),
        Data::Array(parts) => Data::Array(all(parts)?),
        Data::Object(fields) => {
            let fields = fields
                .into_iter()
                .map(|(name, value)| Ok((name, settle(value)?)));
            Data::Object(fields.collect::<Result<_, String>>()?)
        }
        data => data,
    })
}

/// Returns whether the server replaces a value with the current time if it is an
/// outermost field of a new document.
pub(super) fn is_empty_timestamp(data: &Data) -> bool {
    let empty = Timestamp {
        time: 0,
        increment: 0,
    };
    matches!(data, Data::Typed(typed) if typed.name == "Timestamp"
        && timestamp(&typed.arguments) == Some(empty))
}

/// Returns a number that counts something. The server uses more than one type for it.
pub(super) fn as_count(value: &Bson) -> Option<u64> {
    match value {
        Bson::Int32(number) => u64::try_from(*number).ok(),
        Bson::Int64(number) => u64::try_from(*number).ok(),
        // A floating-point number represents every possible count exactly.
        Bson::Double(number) if *number >= 0.0 => Some(*number as u64),
        _ => None,
    }
}

/// Creates the error for a document that has no valid content.
pub(super) fn damaged(error: impl std::fmt::Display) -> Error {
    Error::NotPossible(format!("Yorozu cannot read a document: {error}"))
}

type RawResult<T> = Result<T, mongodb::bson::error::Error>;

fn read_fields(document: &RawDocument) -> RawResult<Fields> {
    document
        .iter_elements()
        .map(|element| {
            let element = element?;
            Ok((element.key().as_str().to_owned(), read_element(&element)?))
        })
        .collect()
}

fn read_list(list: &RawArray) -> RawResult<Vec<Data>> {
    list.iter_elements()
        .map(|element| read_element(&element?))
        .collect()
}

fn read_element(element: &RawElement<'_>) -> RawResult<Data> {
    match element.value() {
        Ok(value) => read(value),
        // Another program can store a text with invalid bytes.
        Err(_) => read(element.value_utf8_lossy()?.as_raw_bson_ref()),
    }
}

fn read(value: RawBsonRef<'_>) -> RawResult<Data> {
    let text = |text: &str| Data::Text(text.to_owned());
    Ok(match value {
        RawBsonRef::Double(number) => Data::Number(write_double(number)),
        RawBsonRef::String(value) => text(value),
        RawBsonRef::Array(list) => Data::Array(read_list(list)?),
        RawBsonRef::Document(document) => reference(read_fields(document)?),
        RawBsonRef::Boolean(value) => Data::Bool(value),
        RawBsonRef::Null => Data::Null,
        RawBsonRef::RegularExpression(pattern) => Data::typed(
            "RegExp",
            [
                text(pattern.pattern.as_str()),
                text(pattern.options.as_str()),
            ],
        ),
        RawBsonRef::JavaScriptCode(code) => Data::typed("Code", [text(code)]),
        RawBsonRef::JavaScriptCodeWithScope(code) => {
            let scope = Data::Object(read_fields(code.scope)?);
            Data::typed("Code", [text(code.code), scope])
        }
        RawBsonRef::Int32(number) => Data::integer(number),
        RawBsonRef::Int64(number) => Data::typed("NumberLong", [Data::Text(number.to_string())]),
        RawBsonRef::Timestamp(time) => Data::typed(
            "Timestamp",
            [Data::integer(time.time), Data::integer(time.increment)],
        ),
        RawBsonRef::Binary(binary) => read_binary(binary),
        RawBsonRef::ObjectId(id) => Data::typed("ObjectId", [Data::Text(id.to_hex())]),
        RawBsonRef::DateTime(date) => Data::typed(
            "ISODate",
            [Data::Text(dates::write(date.timestamp_millis()))],
        ),
        RawBsonRef::Symbol(symbol) => Data::typed("Symbol", [text(symbol)]),
        RawBsonRef::Decimal128(number) => {
            Data::typed("NumberDecimal", [Data::Text(number.to_string())])
        }
        RawBsonRef::Undefined => Data::typed("Undefined", []),
        RawBsonRef::MaxKey => Data::typed("MaxKey", []),
        RawBsonRef::MinKey => Data::typed("MinKey", []),
        RawBsonRef::DbPointer(_) => read_pointer(value),
    })
}

/// Shows a document with exactly the fields of a reference as `DBRef`.
fn reference(fields: Fields) -> Data {
    let names: Vec<&str> = fields.iter().map(|(name, _)| name.as_str()).collect();
    let is_reference = matches!(names.as_slice(), ["$ref", "$id"] | ["$ref", "$id", "$db"])
        && fields[0].1.as_text().is_some()
        && fields
            .get(2)
            .is_none_or(|(_, name)| name.as_text().is_some());
    if is_reference {
        Data::typed("DBRef", fields.into_iter().map(|(_, value)| value))
    } else {
        Data::Object(fields)
    }
}

fn read_binary(binary: RawBinaryRef<'_>) -> Data {
    if binary.subtype == BinarySubtype::Uuid
        && let Ok(bytes) = <[u8; 16]>::try_from(binary.bytes)
    {
        return Data::typed("UUID", [Data::Text(Uuid::from_bytes(bytes).to_string())]);
    }
    let subtype = Data::integer(u8::from(binary.subtype));
    Data::typed(
        "BinData",
        [subtype, Data::Text(BASE64.encode(binary.bytes))],
    )
}

/// Reads the old type DBPointer. The library gives no access to its parts, so the
/// function reads the bytes.
fn read_pointer(value: RawBsonRef<'_>) -> Data {
    let mut document = RawDocumentBuf::new();
    document.append(mongodb::bson::raw::cstr!(""), value);
    let bytes = document.as_bytes();
    // A zero byte follows the text, and another one follows the identifier.
    let end = bytes.len().saturating_sub(ID_LENGTH + 1);
    let name = bytes.get(POINTER_START..end.saturating_sub(1));
    let id = bytes.get(end..end + ID_LENGTH);
    let name = String::from_utf8_lossy(name.unwrap_or_default()).into_owned();
    let id = <[u8; ID_LENGTH]>::try_from(id.unwrap_or_default()).unwrap_or_default();
    let id = Data::typed("ObjectId", [Data::Text(ObjectId::from_bytes(id).to_hex())]);
    Data::typed("DBPointer", [Data::Text(name), id])
}

/// Writes a number with a decimal point or an exponent.
fn write_double(number: f64) -> String {
    if number.is_nan() {
        "NaN".to_owned()
    } else if number.is_infinite() {
        let sign = if number < 0.0 { "-" } else { "" };
        format!("{sign}Infinity")
    } else {
        format!("{number:?}")
    }
}

fn number(text: &str) -> Result<Bson, String> {
    let is_named = text.ends_with("Infinity") || text.ends_with("NaN");
    // An integer has no negative zero.
    if is_named || text == "-0" || text.contains(['.', 'e', 'E']) {
        return match text.parse::<f64>() {
            Ok(number) if is_named || number.is_finite() => Ok(Bson::Double(number)),
            _ => Err(format!(
                "The number {text} is too large. Use NumberDecimal(\"{text}\")."
            )),
        };
    }
    if let Ok(number) = text.parse() {
        return Ok(Bson::Int32(number));
    }
    text.parse().map(Bson::Int64).map_err(|_| {
        format!("The integer {text} has more than 64 bits. Use NumberDecimal(\"{text}\").")
    })
}

/// Creates a value from the call of a type. The names of the old and of the new shell of
/// MongoDB are valid.
fn typed_value(typed: &Typed) -> Result<Bson, String> {
    let name = typed.name.as_str();
    let wrong = |expected: &str| Err(format!("{name} needs {expected}."));
    let arguments = typed.arguments.as_slice();
    Ok(match (name, arguments) {
        ("ObjectId", []) => Bson::ObjectId(ObjectId::new()),
        ("ObjectId", [Data::Text(text)]) => match ObjectId::parse_str(text) {
            Ok(id) => Bson::ObjectId(id),
            Err(_) => return wrong("a text with 24 hexadecimal digits"),
        },
        ("ObjectId", _) => return wrong("a text with 24 hexadecimal digits"),
        ("ISODate" | "Date", []) => Bson::DateTime(DateTime::now()),
        ("ISODate" | "Date", [Data::Text(text)]) => match dates::read(text) {
            Some(date) => Bson::DateTime(DateTime::from_millis(date)),
            None => return wrong("a date such as \"2026-12-31T09:30:00Z\""),
        },
        ("ISODate" | "Date", [number]) => match number.as_integer() {
            Some(date) => Bson::DateTime(DateTime::from_millis(date)),
            None => return wrong("a date such as \"2026-12-31T09:30:00Z\""),
        },
        ("NumberInt" | "Int32", [value]) => {
            match digits(value).and_then(|text| text.parse().ok()) {
                Some(number) => Bson::Int32(number),
                None => return wrong("an integer with 32 bits"),
            }
        }
        ("NumberLong" | "Long", [value]) => {
            match digits(value).and_then(|text| text.parse().ok()) {
                Some(number) => Bson::Int64(number),
                None => return wrong("an integer with 64 bits"),
            }
        }
        ("Double", [value]) => match digits(value).and_then(|text| text.parse().ok()) {
            Some(number) => Bson::Double(number),
            None => return wrong("a number"),
        },
        ("NumberDecimal" | "Decimal128", [value]) => {
            match digits(value).and_then(|text| text.parse().ok()) {
                Some(number) => Bson::Decimal128(number),
                None => return wrong("a number with at most 34 digits"),
            }
        }
        ("Timestamp", _) => match timestamp(arguments) {
            Some(time) => Bson::Timestamp(time),
            None => return wrong("the seconds and a counter, such as Timestamp(1798709400, 1)"),
        },
        ("UUID", []) => Uuid::new().into(),
        ("UUID", [Data::Text(text)]) => match Uuid::parse_str(text) {
            Ok(id) => id.into(),
            Err(_) => return wrong("a text with 32 hexadecimal digits"),
        },
        ("BinData", [subtype, Data::Text(text)]) => {
            let subtype = subtype
                .as_integer()
                .and_then(|subtype| u8::try_from(subtype).ok());
            match (subtype, BASE64.decode(text)) {
                (Some(subtype), Ok(bytes)) => Bson::Binary(Binary {
                    subtype: subtype.into(),
                    bytes,
                }),
                _ => return wrong("a subtype from 0 to 255 and a text in Base64"),
            }
        }
        ("RegExp", [Data::Text(pattern)]) => regex(pattern, "")?,
        ("RegExp", [Data::Text(pattern), Data::Text(flags)]) => regex(pattern, flags)?,
        ("Code", [Data::Text(code)]) => Bson::JavaScriptCode(code.clone()),
        ("Code", [Data::Text(code), Data::Object(scope)]) => {
            Bson::JavaScriptCodeWithScope(JavaScriptCodeWithScope {
                code: code.clone(),
                scope: to_document(scope)?,
            })
        }
        ("DBRef", [Data::Text(collection), id, rest @ ..]) if rest.len() <= 1 => {
            let mut document = Document::new();
            document.insert("$ref", collection.clone());
            document.insert("$id", to_bson(id)?);
            if let [database] = rest {
                document.insert("$db", to_bson(database)?);
            }
            Bson::Document(document)
        }
        ("Symbol" | "BSONSymbol", [Data::Text(symbol)]) => Bson::Symbol(symbol.clone()),
        ("MinKey", []) => Bson::MinKey,
        ("MaxKey", []) => Bson::MaxKey,
        ("Undefined", []) => Bson::Undefined,
        ("DBPointer", _) => {
            return Err("Yorozu cannot write the old type DBPointer. Use DBRef.".to_owned());
        }
        ("BinData", _) => return wrong("a subtype from 0 to 255 and a text in Base64"),
        (
            "Code" | "RegExp" | "DBRef" | "UUID" | "NumberInt" | "Int32" | "NumberLong" | "Long"
            | "Double" | "NumberDecimal" | "Decimal128" | "MinKey" | "MaxKey" | "Symbol",
            _,
        ) => {
            return wrong("other arguments");
        }
        _ => return Err(format!("MongoDB has no type with the name {name}.")),
    })
}

/// Returns the digits of a number, or of a text with a number.
fn digits(value: &Data) -> Option<&str> {
    match value {
        Data::Number(text) | Data::Text(text) => Some(text),
        _ => None,
    }
}

fn timestamp(arguments: &[Data]) -> Option<Timestamp> {
    let (time, increment) = match arguments {
        [time, increment] => (time, increment),
        // The new shell writes `Timestamp({ t: 1, i: 2 })`.
        [parts @ Data::Object(_)] => (parts.get("t")?, parts.get("i")?),
        _ => return None,
    };
    Some(Timestamp {
        time: digits(time)?.parse().ok()?,
        increment: digits(increment)?.parse().ok()?,
    })
}

fn regex(pattern: &str, flags: &str) -> Result<Bson, String> {
    if let Some(flag) = flags.chars().find(|flag| !PATTERN_FLAGS.contains(*flag)) {
        return Err(format!(
            "MongoDB does not know the flag {flag} of a regular expression."
        ));
    }
    // The server reads the flags only in the order of the alphabet.
    let mut flags: Vec<char> = flags.chars().collect();
    flags.sort_unstable();
    flags.dedup();
    let flags = String::from_iter(flags);
    match (CString::try_from(pattern), CString::try_from(flags)) {
        (Ok(pattern), Ok(options)) => Ok(Bson::RegularExpression(Regex { pattern, options })),
        _ => Err("A regular expression cannot contain the character \\0.".to_owned()),
    }
}

#[cfg(test)]
mod tests;
