//! Reads the types of the fields, and chooses the fields for an order.

use super::json;
use crate::{Data, Direction, Error};

/// The types that split a text into words, so the server has no value for an order.
const WORD_TYPES: [&str; 5] = [
    "annotated_text",
    "match_only_text",
    "search_as_you_type",
    "semantic_text",
    "text",
];
/// The types of the vectors that Elasticsearch leaves out of a document.
const VECTOR_TYPES: [&str; 3] = ["dense_vector", "rank_vectors", "sparse_vector"];
const OBJECT: &str = "object";
const NESTED: &str = "nested";
const KEYWORD: &str = "keyword";

/// A field of a mapping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Field<'a> {
    /// The names from the document to the field, with points between them.
    pub name: String,
    pub kind: &'a str,
    pub definition: &'a Data,
    /// The innermost list of objects that contains the field.
    nested: Option<String>,
    /// Whether the field is another form of the field with the outer name.
    pub is_other_form: bool,
}

/// Lists the fields of a mapping such as `{"properties": {}}`.
pub(super) fn fields(mapping: &Data) -> Vec<Field<'_>> {
    let mut fields = Vec::new();
    collect(&mut fields, mapping, "", None);
    fields
}

fn collect<'a>(fields: &mut Vec<Field<'a>>, outer: &'a Data, path: &str, nested: Option<&str>) {
    let join = |path: &str, name: &str| match path {
        "" => name.to_owned(),
        path => format!("{path}.{name}"),
    };
    for (name, definition) in json::fields_at(outer, &["properties"]) {
        let name = join(path, name);
        let kind = json::text_at(definition, &["type"]).unwrap_or(OBJECT);
        fields.push(Field {
            name: name.clone(),
            kind,
            definition,
            nested: nested.map(str::to_owned),
            is_other_form: false,
        });
        for (form, definition) in json::fields_at(definition, &["fields"]) {
            fields.push(Field {
                name: join(&name, form),
                kind: json::text_at(definition, &["type"]).unwrap_or(OBJECT),
                definition,
                nested: nested.map(str::to_owned),
                is_other_form: true,
            });
        }
        let inner = if kind == NESTED {
            Some(name.as_str())
        } else {
            nested
        };
        collect(fields, definition, &name, inner);
    }
}

/// Creates the order for a search. `mappings` contains the mapping of each index.
pub(super) fn sort(mappings: &[&Data], order: &[(String, Direction)]) -> Result<Vec<Data>, Error> {
    let indexes: Vec<Vec<Field<'_>>> = mappings.iter().map(|mapping| fields(mapping)).collect();
    order
        .iter()
        .map(|(name, direction)| {
            let targets = indexes.iter().filter_map(|fields| {
                let field = fields.iter().find(|field| field.name == *name)?;
                Some(target(fields, field))
            });
            let targets = targets.collect::<Result<Vec<_>, _>>()?;
            let first = targets.first();
            if let Some(first) = first
                && let Some(other) = targets.iter().find(|field| field.name != first.name)
            {
                return Err(Error::NotPossible(format!(
                    "The field {name} has different types in the indexes. The order needs {} in \
                     one index and {} in another one. Open one of the indexes instead.",
                    first.name, other.name
                )));
            }
            Ok(rule(name, first, *direction))
        })
        .collect()
}

/// Writes the order for one field. Documents without the field come last.
fn rule(name: &str, field: Option<&&Field<'_>>, direction: Direction) -> Data {
    let direction = match direction {
        Direction::Ascending => "asc",
        Direction::Descending => "desc",
    };
    let (name, kind, nested) = match field {
        Some(field) => (field.name.as_str(), field.kind, field.nested.as_deref()),
        None => (name, KEYWORD, None),
    };
    let mut rule = vec![
        ("order".to_owned(), Data::text(direction)),
        ("missing".to_owned(), Data::text("_last")),
    ];
    // The server knows its own fields, such as `_index`.
    if !name.starts_with('_') {
        rule.push(("unmapped_type".to_owned(), Data::text(kind)));
    }
    if let Some(path) = nested {
        rule.push((
            NESTED.to_owned(),
            json::object([("path", Data::text(path))]),
        ));
    }
    json::object([(name, Data::Object(rule))])
}

/// Returns the field that has a value for the order.
fn target<'a, 'b>(fields: &'b [Field<'a>], field: &'b Field<'a>) -> Result<&'b Field<'a>, Error> {
    let name = &field.name;
    if field.kind == "alias" {
        let path = json::text_at(field.definition, &["path"]).unwrap_or_default();
        let other = fields.iter().find(|other| other.name == path);
        // An alias cannot stand for another alias.
        return match other.filter(|other| other.kind != "alias") {
            Some(other) => target(fields, other),
            None => Ok(field),
        };
    }
    if [OBJECT, NESTED].contains(&field.kind) {
        return Err(Error::NotPossible(format!(
            "The field {name} contains other fields, so it has no order. Select one of its inner \
             fields."
        )));
    }
    if !WORD_TYPES.contains(&field.kind) || json::is(field.definition.get("fielddata"), true) {
        return Ok(field);
    }
    let start = format!("{name}.");
    let mut forms = fields.iter().filter(|other| {
        let form = other.name.strip_prefix(&start);
        other.is_other_form && form.is_some_and(|form| !form.contains('.'))
    });
    let form = forms.find(|form| form.kind == KEYWORD);
    form.ok_or_else(|| {
        Error::NotPossible(format!(
            "The server cannot order the documents by {name}. Its type {} contains only single \
             words, and the field has no other form of the type {KEYWORD}.",
            field.kind
        ))
    })
}

/// Explains why the documents of an index are not complete. `index` contains the mapping
/// and the settings with flat names.
pub(super) fn missing_content(index: &Data, can_miss_vectors: bool) -> Option<&'static str> {
    let source = &["mappings", "_source"];
    let is_empty = |name| {
        let names = json::at(index, source).and_then(|source| source.get(name));
        names.is_none_or(|names| matches!(names, Data::Null) || names.count() == Some(0))
    };
    let is_disabled = |mode: Option<&str>| mode.is_some_and(|mode| mode == "disabled");
    let mode = json::text_at(index, &["mappings", "_source", "mode"]);
    let setting = json::text_at(index, &["settings", "index.mapping.source.mode"]);
    if json::is(json::at(index, &["mappings", "_source", "enabled"]), false)
        || is_disabled(mode)
        || is_disabled(setting)
    {
        return Some("The index does not store the content of its documents.");
    }
    if !is_empty("includes") || !is_empty("excludes") {
        return Some("The index stores only some fields of its documents.");
    }
    let mapping = index.get("mappings").unwrap_or(&Data::Null);
    let has_vector = || {
        let fields = fields(mapping);
        fields
            .iter()
            .any(|field| VECTOR_TYPES.contains(&field.kind))
    };
    (can_miss_vectors && has_vector()).then_some(
        "The server can leave out the vectors of the documents, and the user is not allowed to \
         see its version.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAPPING: &str = r#"{"properties": {
        "status": {"type": "keyword"},
        "title": {"type": "text", "fields": {"words": {"type": "text"},
            "raw": {"type": "keyword", "ignore_above": 256}}},
        "note": {"type": "text"},
        "old": {"type": "text", "fielddata": true},
        "short": {"type": "alias", "path": "title"},
        "customer": {"properties": {"name": {"type": "text"}, "age": {"type": "integer"}}},
        "items": {"type": "nested", "properties": {"price": {"type": "double"},
            "maker": {"properties": {"id": {"type": "long"}}}}}}}"#;

    fn sort_text(mappings: &[&str], name: &str) -> Result<String, Error> {
        let mappings: Vec<Data> = mappings
            .iter()
            .map(|text| Data::parse(text).unwrap())
            .collect();
        let mappings: Vec<&Data> = mappings.iter().collect();
        let order = [(name.to_owned(), Direction::Descending)];
        sort(&mappings, &order).map(|rules| Data::Array(rules).to_text())
    }

    #[test]
    fn the_names_of_the_fields_contain_the_path() {
        let mapping = Data::parse(MAPPING).unwrap();
        let fields = fields(&mapping);
        let names: Vec<(&str, &str)> = fields
            .iter()
            .map(|field| (field.name.as_str(), field.kind))
            .collect();
        assert!(names.contains(&("customer", "object")));
        assert!(names.contains(&("customer.age", "integer")));
        assert!(names.contains(&("title.raw", "keyword")));
        assert!(names.contains(&("items.maker.id", "long")));
        assert!(super::fields(&Data::parse("{}").unwrap()).is_empty());
    }

    #[test]
    fn the_order_uses_a_field_with_a_value() {
        let sort = |name| sort_text(&[MAPPING], name).unwrap();
        assert_eq!(
            sort("status"),
            r#"[{"status": {"order": "desc", "missing": "_last", "unmapped_type": "keyword"}}]"#
        );
        for name in ["title", "short", "title.raw"] {
            assert!(sort(name).starts_with(r#"[{"title.raw": "#), "{name}");
        }
        assert!(sort("old").starts_with(r#"[{"old": "#));
        assert!(sort("customer.age").contains(r#""unmapped_type": "integer""#));
        assert!(sort("items.maker.id").ends_with(r#""nested": {"path": "items"}}}]"#));
        assert!(sort("unknown").contains(r#""unmapped_type": "keyword""#));
        assert!(!sort("_index").contains("unmapped_type"));
    }

    #[test]
    fn a_field_without_a_value_has_an_explanation() {
        for (name, part) in [
            ("note", "no other form"),
            ("customer.name", "single words"),
            ("customer", "inner fields"),
            ("items", "inner fields"),
        ] {
            let error = sort_text(&[MAPPING], name).unwrap_err().to_string();
            assert!(error.contains(part), "{error}");
        }
    }

    #[test]
    fn the_indexes_of_an_alias_need_the_same_field() {
        let keyword = r#"{"properties": {"title": {"type": "keyword"}}}"#;
        let error = sort_text(&[MAPPING, keyword], "title").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("title.raw in one index and title")
        );
        // One of the indexes does not have the field.
        let sort = sort_text(&["{}", MAPPING], "title").unwrap();
        assert!(sort.starts_with(r#"[{"title.raw": "#), "{sort}");
    }

    #[test]
    fn an_index_can_miss_a_part_of_the_content() {
        let missing = |text: &str| missing_content(&Data::parse(text).unwrap(), true);
        assert_eq!(missing(r#"{"mappings": {}, "settings": {}}"#), None);
        assert_eq!(
            missing(r#"{"mappings": {"_source": {"excludes": []}}}"#),
            None
        );
        for text in [
            r#"{"mappings": {"_source": {"enabled": false}}}"#,
            r#"{"mappings": {"_source": {"mode": "disabled"}}}"#,
            r#"{"settings": {"index.mapping.source.mode": "disabled"}}"#,
        ] {
            assert!(missing(text).unwrap().contains("does not store"), "{text}");
        }
        for text in [
            r#"{"mappings": {"_source": {"excludes": ["a.*"]}}}"#,
            r#"{"mappings": {"_source": {"includes": ["a"], "excludes": []}}}"#,
        ] {
            assert!(missing(text).unwrap().contains("only some"), "{text}");
        }
        let vector = r#"{"mappings": {"properties": {"v": {"type": "dense_vector"}}}}"#;
        assert!(missing(vector).unwrap().contains("vectors"));
        assert_eq!(missing_content(&Data::parse(vector).unwrap(), false), None);
    }
}
