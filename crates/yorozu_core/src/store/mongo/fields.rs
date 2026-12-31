//! Finds the fields of a collection in a sample of its documents.

use std::collections::HashMap;

use mongodb::bson::{RawBsonRef, RawDocument};

/// The number of different fields in the list. A collection can use identifiers as the
/// names of fields, and then every document has other fields.
const MAX_FIELDS: usize = 1_000;

/// The fields of the documents, in the order of their first occurrence.
#[derive(Debug, Default)]
pub(super) struct Fields {
    fields: Vec<Field>,
    positions: HashMap<String, usize>,
    /// The number of documents.
    pub documents: usize,
    /// Whether the documents have more fields than the list.
    pub is_limited: bool,
}

#[derive(Debug)]
struct Field {
    path: String,
    /// The number of documents with the field.
    documents: usize,
    /// The last document with the field. A list can contain a field more than once.
    last: usize,
    /// The types, and the number of values of each type.
    types: Vec<(&'static str, usize)>,
}

impl Fields {
    /// Adds the fields of a document.
    pub fn add(&mut self, document: &RawDocument) {
        self.documents += 1;
        self.add_fields("", document);
    }

    /// Returns the paths of the fields.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.fields.iter().map(|field| field.path.as_str())
    }

    /// Returns a row with the path, the types, and the share of the documents for each
    /// field.
    pub fn rows(&self) -> Vec<Vec<String>> {
        let rows = self.fields.iter().map(|field| {
            let mut types = field.types.clone();
            // The sort keeps the order of types with the same number of values.
            types.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
            let types: Vec<&str> = types.iter().map(|(name, _)| *name).collect();
            let share = share(field.documents, self.documents);
            vec![field.path.clone(), types.join(", "), share]
        });
        rows.collect()
    }

    fn add_fields(&mut self, parent: &str, document: &RawDocument) {
        // A damaged document ends the iteration.
        for (name, value) in document.iter().map_while(Result::ok) {
            let path = match parent {
                "" => name.as_str().to_owned(),
                parent => format!("{parent}.{name}"),
            };
            self.add_value(path, value);
        }
    }

    fn add_value(&mut self, path: String, value: RawBsonRef<'_>) {
        if !self.count(&path, type_name(value)) {
            return;
        }
        match value {
            RawBsonRef::Document(document) => self.add_fields(&path, document),
            RawBsonRef::Array(list) => {
                let path = format!("{path}[]");
                for value in list.into_iter().map_while(Result::ok) {
                    self.add_value(path.clone(), value);
                }
            }
            _ => {}
        }
    }

    /// Counts a value. Returns whether the field is in the list.
    fn count(&mut self, path: &str, kind: &'static str) -> bool {
        let position = match self.positions.get(path) {
            Some(position) => *position,
            None if self.fields.len() == MAX_FIELDS => {
                self.is_limited = true;
                return false;
            }
            None => {
                self.fields.push(Field {
                    path: path.to_owned(),
                    documents: 0,
                    last: 0,
                    types: Vec::new(),
                });
                self.positions
                    .insert(path.to_owned(), self.fields.len() - 1);
                self.fields.len() - 1
            }
        };
        let field = &mut self.fields[position];
        if field.last != self.documents {
            field.last = self.documents;
            field.documents += 1;
        }
        match field.types.iter_mut().find(|(name, _)| *name == kind) {
            Some((_, count)) => *count += 1,
            None => field.types.push((kind, 1)),
        }
        true
    }
}

/// Writes a part as a percentage. Only a complete part is 100%.
fn share(part: usize, whole: usize) -> String {
    let percent = part * 100 / whole.max(1);
    match percent {
        0 => "<1%".to_owned(),
        percent => format!("{percent}%"),
    }
}

/// Returns the name of a type for the operator `$type` of MongoDB.
fn type_name(value: RawBsonRef<'_>) -> &'static str {
    match value {
        RawBsonRef::Double(_) => "double",
        RawBsonRef::String(_) => "string",
        RawBsonRef::Array(_) => "array",
        RawBsonRef::Document(_) => "object",
        RawBsonRef::Boolean(_) => "bool",
        RawBsonRef::Null => "null",
        RawBsonRef::RegularExpression(_) => "regex",
        RawBsonRef::JavaScriptCode(_) => "javascript",
        RawBsonRef::JavaScriptCodeWithScope(_) => "javascriptWithScope",
        RawBsonRef::Int32(_) => "int",
        RawBsonRef::Int64(_) => "long",
        RawBsonRef::Timestamp(_) => "timestamp",
        RawBsonRef::Binary(_) => "binData",
        RawBsonRef::ObjectId(_) => "objectId",
        RawBsonRef::DateTime(_) => "date",
        RawBsonRef::Symbol(_) => "symbol",
        RawBsonRef::Decimal128(_) => "decimal",
        RawBsonRef::Undefined => "undefined",
        RawBsonRef::MaxKey => "maxKey",
        RawBsonRef::MinKey => "minKey",
        RawBsonRef::DbPointer(_) => "dbPointer",
    }
}

#[cfg(test)]
mod tests {
    use mongodb::bson::rawdoc;

    use super::*;

    #[test]
    fn a_field_has_its_types_and_its_share() {
        let mut fields = Fields::default();
        fields.add(&rawdoc! {
            "_id": 1,
            "total": 5_i64,
            "items": [{ "name": "a" }, { "name": 2 }, { "name": "b" }, 7],
        });
        fields.add(&rawdoc! { "_id": 2, "total": 1.5, "address": { "city": "Chiba" } });
        fields.add(&rawdoc! { "_id": 3, "total": 2.5, "items": [], "address": null });
        let expected = [
            ["_id", "int", "100%"],
            ["total", "double, long", "100%"],
            ["items", "array", "66%"],
            ["items[]", "object, int", "33%"],
            ["items[].name", "string, int", "33%"],
            ["address", "object, null", "66%"],
            ["address.city", "string", "33%"],
        ];
        assert_eq!(fields.rows(), expected);
        assert_eq!(fields.documents, 3);
        assert_eq!(share(1, 1000), "<1%");
        assert_eq!(share(999, 1000), "99%");
    }

    #[test]
    fn the_list_has_a_limit() {
        let mut fields = Fields::default();
        for number in 0..=MAX_FIELDS {
            let mut document = rawdoc! {};
            let name = format!("user{number}");
            document.append(mongodb::bson::raw::CString::try_from(name).unwrap(), 1);
            fields.add(&document);
        }
        assert_eq!(fields.paths().count(), MAX_FIELDS);
        assert!(fields.is_limited);
    }
}
