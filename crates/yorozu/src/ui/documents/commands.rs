//! The conditions and the commands that the menu writes, in the languages of the databases.

use yorozu_core::{
    Data, PlaceKind, StoreKind,
    store::{cassandra, dynamodb, neo4j::write_condition},
};

use super::columns::{ADDRESS, Column};

/// The number of neighbors in the graph. More of them do not fit on the screen.
const NEIGHBOR_LIMIT: usize = 100;
/// The largest length of a condition in PartiQL or in CQL, in bytes. The user cannot read a
/// longer one in the field.
const CONDITION_LIMIT: usize = 1_000;

/// Writes the condition for all documents with a value. `None` means that the documents do not
/// have the field. Returns nothing if the language has no such condition.
///
/// `is_first` tells that the column is the first one of the table. In Cassandra, the first column
/// is a part of the partition key.
pub fn condition(
    store: StoreKind,
    place: PlaceKind,
    column: &Column,
    is_first: bool,
    value: Option<&Data>,
) -> Option<String> {
    match store {
        StoreKind::DynamoDb => {
            return in_one_line(dynamodb::write_condition(column.sort_name()?, value)?);
        }
        StoreKind::Cassandra => {
            let is_key = is_first && column.is_key();
            return in_one_line(cassandra::write_condition(
                column.sort_name()?,
                value,
                is_key,
            )?);
        }
        StoreKind::MongoDb | StoreKind::Redis | StoreKind::Neo4j | StoreKind::Search => {}
    }
    let variable = match place {
        PlaceKind::Label => "n",
        PlaceKind::RelationshipType => "r",
        PlaceKind::Index | PlaceKind::Alias | PlaceKind::DataStream => {
            return search_condition(column, value);
        }
        _ => return document_condition(column, value),
    };
    let target = match column {
        Column::Id => format!("elementId({variable})"),
        Column::From => format!("elementId(startNode({variable}))"),
        Column::To => format!("elementId(endNode({variable}))"),
        Column::Labels => return None,
        Column::Key(name) | Column::Field(name) => {
            let property = format!("{variable}.{}", name_in_cypher(name));
            return write_condition(&property, value);
        }
    };
    // A new part of the graph has no identifier yet.
    write_condition(&target, Some(value?))
}

/// Returns a condition that the field can show. The field has one line, and both languages have
/// no other form for a line break in a text.
fn in_one_line(condition: String) -> Option<String> {
    let is_line = !condition.contains(['\n', '\r', '\t']);
    (is_line && condition.len() <= CONDITION_LIMIT).then_some(condition)
}

fn document_condition(column: &Column, value: Option<&Data>) -> Option<String> {
    let name = Data::text(column.sort_name()?).to_text();
    Some(match value {
        None => format!("{{{name}: {{\"$exists\": false}}}}"),
        // The condition `null` also finds the documents without the field.
        Some(Data::Null) => format!("{{{name}: {{\"$type\": \"null\"}}}}"),
        // MongoDB reads operators in an object, and a pattern in a regular expression.
        Some(value @ Data::Object(_)) => format!("{{{name}: {{\"$eq\": {}}}}}", value.to_text()),
        Some(Data::Typed(typed)) if typed.name == "RegExp" => {
            let value = Data::Typed(typed.clone()).to_text();
            format!("{{{name}: {{\"$eq\": {value}}}}}")
        }
        Some(value) => format!("{{{name}: {}}}", value.to_text()),
    })
}

/// Writes a query in JSON. A search engine finds the documents with one of the values of a list,
/// and it has no query for a complete object.
fn search_condition(column: &Column, value: Option<&Data>) -> Option<String> {
    let name = column.sort_name()?;
    let field = Data::text(name).to_text();
    Some(match value {
        // The index has no entry for null, so both cases are equal.
        None | Some(Data::Null) => {
            format!(r#"{{"bool": {{"must_not": {{"exists": {{"field": {field}}}}}}}}}"#)
        }
        // The server has a query of its own for the identifiers.
        Some(value @ Data::Text(_)) if column.is_key() => {
            format!(r#"{{"ids": {{"values": [{}]}}}}"#, value.to_text())
        }
        Some(value @ Data::Text(_)) if ADDRESS.contains(&name) => {
            format!(r#"{{"term": {{{field}: {}}}}}"#, value.to_text())
        }
        // The type of the field is unknown here. The query finds the words of a text field in
        // their order, and the complete value of all other fields.
        Some(value @ Data::Text(_)) => {
            format!(r#"{{"match_phrase": {{{field}: {}}}}}"#, value.to_text())
        }
        Some(value @ (Data::Number(_) | Data::Bool(_))) => {
            format!(r#"{{"term": {{{field}: {}}}}}"#, value.to_text())
        }
        Some(_) => return None,
    })
}

/// Writes a name of a property. Backticks permit every character.
fn name_in_cypher(name: &str) -> String {
    let mut characters = name.chars();
    let is_simple = characters
        .next()
        .is_some_and(|first| first.is_alphabetic() || first == '_')
        && characters.all(|part| part.is_alphanumeric() || part == '_');
    if is_simple {
        name.to_owned()
    } else {
        format!("`{}`", name.replace('`', "``"))
    }
}

/// Writes the command for a node with its neighbors, or for a relationship with its nodes. A
/// document has no graph.
pub fn graph(document: &Data) -> Option<String> {
    let (pattern, variable, id) = match document {
        // The length 0 is the node itself, because a node can be without neighbors.
        Data::Node(node) => ("(n)-[*0..1]-()", "n", &node.id),
        Data::Relationship(relationship) => ("()-[r]->()", "r", &relationship.id),
        _ => return None,
    };
    if id.is_empty() {
        return None;
    }
    let id = Data::text(id).to_text();
    Some(format!(
        "MATCH p = {pattern}\nWHERE elementId({variable}) = {id}\nRETURN p LIMIT {NEIGHBOR_LIMIT}"
    ))
}

#[cfg(test)]
mod tests {
    use yorozu_core::Node;

    use super::*;

    #[test]
    fn a_document_condition_is_an_object() {
        let write = |value: Option<&Data>| {
            let column = Column::Field("a b".to_owned());
            condition(
                StoreKind::MongoDb,
                PlaceKind::Collection,
                &column,
                false,
                value,
            )
            .unwrap()
        };
        assert_eq!(write(Some(&Data::text("x\"y"))), r#"{"a b": "x\"y"}"#);
        assert_eq!(write(Some(&Data::Null)), r#"{"a b": {"$type": "null"}}"#);
        assert_eq!(write(None), r#"{"a b": {"$exists": false}}"#);
        let size = Data::Object(vec![("w".to_owned(), Data::integer(1))]);
        assert_eq!(write(Some(&size)), r#"{"a b": {"$eq": {"w": 1}}}"#);
        for text in [write(Some(&size)), write(None)] {
            assert!(Data::parse(&text).is_ok(), "{text}");
        }
    }

    #[test]
    fn a_search_condition_is_a_query() {
        let write = |name: &str, value: Option<&Data>| {
            let column = match name {
                "_id" => Column::Key(name.to_owned()),
                _ => Column::Field(name.to_owned()),
            };
            condition(StoreKind::Search, PlaceKind::Index, &column, false, value)
        };
        let city = Data::text("São \"Paulo\"");
        for (name, value, text) in [
            (
                "customer.city",
                Some(&city),
                r#"{"match_phrase": {"customer.city": "São \"Paulo\""}}"#,
            ),
            (
                "total",
                Some(&Data::Number("12345678901234567890.10".to_owned())),
                r#"{"term": {"total": 12345678901234567890.10}}"#,
            ),
            (
                "is_open",
                Some(&Data::Bool(true)),
                r#"{"term": {"is_open": true}}"#,
            ),
            (
                "_id",
                Some(&Data::text("1001")),
                r#"{"ids": {"values": ["1001"]}}"#,
            ),
            (
                "_index",
                Some(&Data::text("orders")),
                r#"{"term": {"_index": "orders"}}"#,
            ),
            (
                "note",
                None,
                r#"{"bool": {"must_not": {"exists": {"field": "note"}}}}"#,
            ),
        ] {
            let written = write(name, value).unwrap();
            assert_eq!(written, text);
            assert!(Data::parse(&written).is_ok(), "{written}");
        }
        assert_eq!(write("note", Some(&Data::Null)), write("note", None));
        assert_eq!(write("items", Some(&Data::Array(Vec::new()))), None);
        assert_eq!(write("customer", Some(&Data::Object(Vec::new()))), None);
    }

    #[test]
    fn a_condition_of_a_table_fits_into_the_field() {
        let write = |store, column: &Column, is_first, value: Option<&Data>| {
            condition(store, PlaceKind::Table, column, is_first, value)
        };
        let (key, other) = (
            Column::Key("customer".to_owned()),
            Column::Field("order".to_owned()),
        );
        let paid = Data::text("paid");
        let dynamodb = |column: &Column, value: Option<&Data>| {
            write(StoreKind::DynamoDb, column, false, value)
        };
        assert_eq!(
            dynamodb(&other, Some(&paid)).unwrap(),
            r#""order" = 'paid'"#
        );
        assert_eq!(dynamodb(&other, None).unwrap(), r#""order" IS MISSING"#);
        assert_eq!(
            dynamodb(&other, Some(&Data::Null)).unwrap(),
            r#""order" IS NULL"#
        );
        let cassandra = |column: &Column, is_first, value: Option<&Data>| {
            write(StoreKind::Cassandra, column, is_first, value)
        };
        assert_eq!(
            cassandra(&key, true, Some(&paid)).unwrap(),
            "customer = 'paid'"
        );
        // The second part of a key does not select a partition.
        assert_eq!(
            cassandra(&key, false, Some(&paid)).unwrap(),
            "customer = 'paid' ALLOW FILTERING"
        );
        // A table can be without a key that the app knows.
        assert_eq!(
            cassandra(&other, true, Some(&paid)).unwrap(),
            "\"order\" = 'paid' ALLOW FILTERING"
        );
        assert_eq!(cassandra(&other, false, None), None);
        for text in ["a\nb".to_owned(), "a\tb".to_owned(), "b".repeat(2_000)] {
            let value = Data::text(text);
            assert_eq!(dynamodb(&other, Some(&value)), None);
            assert_eq!(cassandra(&key, true, Some(&value)), None);
        }
    }

    #[test]
    fn a_graph_condition_names_the_variable() {
        let condition = |place, column: &Column, value: Option<&Data>| {
            condition(StoreKind::Neo4j, place, column, false, value)
        };
        let write = |kind, column: &str, value: Option<&Data>| {
            condition(kind, &Column::Field(column.to_owned()), value).unwrap()
        };
        let city = Data::text("Kyoto");
        assert_eq!(
            write(PlaceKind::Label, "city", Some(&city)),
            "n.city = 'Kyoto'"
        );
        let place = Data::typed("Point", [Data::text("SRID=4326;POINT (139.7 35.6)")]);
        assert_eq!(
            write(PlaceKind::Label, "place", Some(&place)),
            "n.place = point({srid: 4326, x: 139.7, y: 35.6})"
        );
        assert_eq!(
            write(PlaceKind::RelationshipType, "first name", None),
            "r.`first name` IS NULL"
        );
        let id = Data::text("4:a:1");
        assert_eq!(
            condition(PlaceKind::Label, &Column::Id, Some(&id)).unwrap(),
            "elementId(n) = '4:a:1'"
        );
        let bytes = Data::typed("Base64", [Data::text("AQID")]);
        let column = Column::Field("photo".to_owned());
        assert_eq!(condition(PlaceKind::Label, &column, Some(&bytes)), None);
        assert_eq!(condition(PlaceKind::Label, &Column::Id, None), None);
        assert_eq!(condition(PlaceKind::Label, &Column::Labels, None), None);
    }

    #[test]
    fn a_new_node_has_no_graph() {
        let node = |id: &str| {
            Data::Node(Box::new(Node {
                id: id.to_owned(),
                labels: Vec::new(),
                properties: Vec::new(),
            }))
        };
        assert_eq!(graph(&node("")), None);
        let text = graph(&node("4:a:1")).unwrap();
        assert!(text.contains(r#"elementId(n) = "4:a:1""#), "{text}");
        assert_eq!(graph(&Data::Null), None);
    }
}
