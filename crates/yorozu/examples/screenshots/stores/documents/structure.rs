//! Describes a collection from all its documents.

use yorozu_core::{Data, Place, PlaceKind, Structure};

use super::super::listing;

/// The name, the keys, and the properties of an index.
type Index = (&'static str, &'static str, &'static str);

const ID_INDEX: Index = ("_id_", r#"{"_id": 1}"#, "");

/// Returns the indexes of a collection except the one that every collection has.
fn indexes(collection: &str) -> &'static [Index] {
    match collection {
        "customers" => &[("email_1", r#"{"email": 1}"#, "unique")],
        "orders" => &[
            ("number_1", r#"{"number": 1}"#, "unique"),
            (
                "customer.id_1_placed_at_-1",
                r#"{"customer.id": 1, "placed_at": -1}"#,
                "",
            ),
        ],
        "products" => &[
            ("sku_1", r#"{"sku": 1}"#, "unique"),
            ("tags_1", r#"{"tags": 1}"#, ""),
        ],
        _ => &[],
    }
}

/// Returns the options that differ from the ones of a new collection.
fn options(kind: PlaceKind) -> &'static [(&'static str, &'static str)] {
    match kind {
        PlaceKind::View => &[
            ("viewOn", r#""orders""#),
            (
                "pipeline",
                r#"[{"$group": {"_id": {"$dateToString": {"format": "%Y-%m", "date": "$placed_at"}}, "orders": {"$sum": 1}, "total": {"$sum": "$total"}}}, {"$sort": {"_id": 1}}]"#,
            ),
        ],
        PlaceKind::TimeSeries => &[(
            "timeseries",
            r#"{"timeField": "measured_at", "metaField": "page", "granularity": "minutes"}"#,
        )],
        _ => &[],
    }
}

/// A field of the documents.
struct Field {
    path: String,
    types: Vec<&'static str>,
    /// The number of documents with the field.
    documents: usize,
    /// The last document that added to the number.
    last: usize,
}

pub fn describe(place: &Place, documents: &[Data]) -> Structure {
    let mut fields: Vec<Field> = Vec::new();
    for (number, document) in documents.iter().enumerate() {
        add(&mut fields, "", document, number);
    }
    let rows = fields.into_iter().map(|field| {
        let share = field.documents * 100 / documents.len();
        let share = match share {
            0 => "<1%".to_owned(),
            share => format!("{share}%"),
        };
        [field.path, field.types.join(", "), share]
    });
    let note = format!(
        "The fields come from a sample of {} documents. Other documents can have more fields.",
        documents.len()
    );
    let mut listings = vec![listing(
        "Fields",
        ["Field", "Types", "Documents"],
        rows,
        Some(note),
    )];
    let mut all = vec![ID_INDEX];
    all.extend(indexes(place.name()));
    if place.kind == PlaceKind::Collection {
        let rows = all
            .iter()
            .map(|(name, keys, properties)| [name, keys, properties].map(|text| text.to_string()));
        let columns = ["Name", "Keys", "Properties"];
        listings.push(listing("Indexes", columns, rows, None));
    }
    let options = options(place.kind);
    if !options.is_empty() {
        let rows = options
            .iter()
            .map(|(name, value)| [name.to_string(), value.to_string()]);
        listings.push(listing("Options", ["Option", "Value"], rows, None));
    }
    if place.kind != PlaceKind::View {
        let size: usize = documents.iter().map(|data| data.to_text().len()).sum();
        let average = size / documents.len().max(1);
        let rows = [
            ("Documents", documents.len().to_string()),
            ("Size of the documents", format!("{size} bytes")),
            ("Average size of a document", format!("{average} bytes")),
        ];
        let rows = rows.map(|(name, value)| [name.to_owned(), value]);
        listings.push(listing("Statistics", ["Name", "Value"], rows, None));
    }
    Structure {
        listings,
        definition: Some(definition(place, options)),
    }
}

/// Adds the fields of a document, and of the documents in it.
fn add(fields: &mut Vec<Field>, path: &str, data: &Data, number: usize) {
    match data {
        Data::Object(parts) => {
            for (name, value) in parts {
                let dot = if path.is_empty() { "" } else { "." };
                let path = format!("{path}{dot}{name}");
                count(fields, &path, value, number);
                add(fields, &path, value, number);
            }
        }
        Data::Array(parts) => {
            let path = format!("{path}[]");
            for part in parts {
                count(fields, &path, part, number);
                add(fields, &path, part, number);
            }
        }
        _ => {}
    }
}

fn count(fields: &mut Vec<Field>, path: &str, data: &Data, number: usize) {
    let kind = type_name(data);
    match fields.iter_mut().find(|field| field.path == path) {
        Some(field) => {
            if !field.types.contains(&kind) {
                field.types.push(kind);
            }
            // A list can contain the field more than once.
            field.documents += usize::from(field.last != number);
            field.last = number;
        }
        None => fields.push(Field {
            path: path.to_owned(),
            types: vec![kind],
            documents: 1,
            last: number,
        }),
    }
}

/// Returns the name of a type as `$type` returns it.
fn type_name(data: &Data) -> &'static str {
    match data {
        Data::Null => "null",
        Data::Bool(_) => "bool",
        Data::Number(text) if text.contains(['.', 'e', 'N', 'I']) => "double",
        Data::Number(_) => "int",
        Data::Text(_) => "string",
        Data::Array(_) => "array",
        Data::Typed(typed) => match typed.name.as_str() {
            "ObjectId" => "objectId",
            "ISODate" => "date",
            "NumberDecimal" => "decimal",
            "NumberLong" => "long",
            _ => "other",
        },
        _ => "object",
    }
}

fn definition(place: &Place, options: &[(&str, &str)]) -> String {
    let name = place.name();
    let options = options
        .iter()
        .map(|(name, value)| format!(r#""{name}": {value}"#));
    let options: Vec<String> = options.collect();
    let options = match options.as_slice() {
        [] => String::new(),
        options => format!(", {{{}}}", options.join(", ")),
    };
    let mut lines = vec![format!("db.createCollection(\"{name}\"{options});")];
    for (index, keys, properties) in indexes(name) {
        let unique = match *properties {
            "unique" => r#", "unique": true"#,
            _ => "",
        };
        lines.push(format!(
            r#"db.{name}.createIndex({keys}, {{"name": "{index}"{unique}}});"#
        ));
    }
    lines.join("\n")
}
