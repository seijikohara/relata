//! Creates the commands for the changes of documents.

use std::collections::HashSet;

use mongodb::bson::{Bson, Document as Fields, doc, oid::ObjectId};

use super::{names, values};
use crate::{
    Data, Error, field,
    store::{Document, DocumentChange, Place, PlaceKind},
};

/// The field that identifies a document.
pub(super) const ID: &str = "_id";
/// The explanation for a new document without an identifier. The server would choose one, and
/// the reversal could not find the document.
const NO_ID: &str = "The new document has no field _id, so Yorozu could not undo the change. Add \
                     the field, for example _id: ObjectId().";

/// A change, and the command for it.
#[derive(Debug)]
pub(super) struct Step {
    /// The command, or `None` if the change has no effect.
    pub command: Option<Fields>,
    /// The command in the language of the console.
    pub text: Option<String>,
    /// The document for the message about a conflict.
    pub subject: String,
    /// The change that restores the previous content, or `None` if the server cannot do it.
    pub undo: Option<DocumentChange>,
}

/// Writes the commands of the MongoDB shell for changes, as the review shows them. A change
/// without a difference has no command.
///
/// # Errors
///
/// Returns an error if a change is not possible for the place, or if MongoDB has no form for a
/// value.
pub fn write_changes(place: &Place, changes: &[DocumentChange]) -> Result<Vec<String>, Error> {
    check(place, changes)?;
    let texts = changes.iter().map(|change| Ok(step(place, change)?.text));
    let texts = texts.collect::<Result<Vec<_>, Error>>()?;
    Ok(texts.into_iter().flatten().collect())
}

/// Checks whether the changes are possible for a place.
pub(super) fn check(place: &Place, changes: &[DocumentChange]) -> Result<(), Error> {
    let only_inserts = changes
        .iter()
        .all(|change| matches!(change, DocumentChange::Insert(_)));
    let text = match place.kind {
        PlaceKind::View => "A view is read-only. Change the documents of its collection.",
        PlaceKind::TimeSeries if !only_inserts => {
            "A time series accepts only new documents. MongoDB cannot change or delete a single \
             measurement."
        }
        _ => return Ok(()),
    };
    Err(Error::NotPossible(text.to_owned()))
}

/// Calculates the values of a content that would be different for each command, and adds the
/// identifier to a new document. The identifier moves to the start. The user then sees the same
/// document that the server stores.
pub(super) fn settle(content: Data, is_new: bool) -> Result<Data, Error> {
    let mut content = values::settle(content).map_err(Error::NotPossible)?;
    if let Data::Object(fields) = &mut content {
        if is_new && field(fields, ID).is_none() {
            let id = Data::typed("ObjectId", [Data::Text(ObjectId::new().to_hex())]);
            fields.push((ID.to_owned(), id));
        }
        move_id_first(fields);
    }
    Ok(content)
}

/// Calculates the values of a change that would be different for each command. The reversal
/// needs the values that the server received.
pub(super) fn settled(change: &DocumentChange) -> Result<DocumentChange, Error> {
    let settle = |value: &Data| settle(value.clone(), false);
    Ok(match change {
        DocumentChange::Insert(value) => DocumentChange::Insert(settle(value)?),
        DocumentChange::Replace { before, after } => DocumentChange::Replace {
            before: before.clone(),
            after: settle(after)?,
        },
        DocumentChange::Delete(document) => DocumentChange::Delete(document.clone()),
    })
}

/// Creates the command for a change.
pub(super) fn step(place: &Place, change: &DocumentChange) -> Result<Step, Error> {
    let collection = place.name();
    let mut step = match change {
        DocumentChange::Insert(value) => insert(collection, value),
        DocumentChange::Replace { before, after } => replace(collection, before, after),
        DocumentChange::Delete(document) => delete(collection, document),
    }?;
    // A time series accepts no removal of a document.
    if place.kind == PlaceKind::TimeSeries || (step.command.is_some() && is_adjusted(change)) {
        step.undo = None;
    }
    Ok(step)
}

/// Returns whether the server stores another content than the one of the change, or of its
/// reversal.
fn is_adjusted(change: &DocumentChange) -> bool {
    let has_empty = |value: &Data| {
        let mut fields = value.fields().into_iter().flatten();
        fields.any(|(_, value)| values::is_empty_timestamp(value))
    };
    match change {
        DocumentChange::Insert(value) => has_empty(value),
        DocumentChange::Replace { before, after } => has_empty(&before.value) || has_empty(after),
        DocumentChange::Delete(document) => has_empty(&document.value),
    }
}

fn insert(collection: &str, value: &Data) -> Result<Step, Error> {
    let value = id_first(value)?;
    let document = to_document(&value)?;
    let id = value.get(ID).cloned();
    let id = id.ok_or_else(|| Error::NotPossible(NO_ID.to_owned()))?;
    Ok(Step {
        text: Some(text(collection, "insertOne", &[document.clone().into()])),
        command: Some(doc! { "insert": collection, "documents": [document] }),
        subject: subject(&id),
        undo: Some(DocumentChange::Delete(Document {
            id,
            value,
            version: None,
        })),
    })
}

fn delete(collection: &str, document: &Document) -> Result<Step, Error> {
    let condition = same_document(document)?;
    let arguments = [condition.clone().into(), options().into()];
    let mut change = doc! { "q": condition, "limit": 1 };
    change.extend(options());
    Ok(Step {
        text: Some(text(collection, "deleteOne", &arguments)),
        command: Some(doc! { "delete": collection, "deletes": [change] }),
        subject: subject(&document.id),
        // A collection of the server itself can have documents without an identifier.
        undo: document
            .value
            .get(ID)
            .map(|_| DocumentChange::Insert(document.value.clone())),
    })
}

fn replace(collection: &str, before: &Document, after: &Data) -> Result<Step, Error> {
    if after.get(ID) != Some(&before.id) {
        return Err(Error::NotPossible(format!(
            "The field {ID} identifies the document, so it cannot change. Add a new document, and \
             delete the old one."
        )));
    }
    let after = id_first(after)?;
    let is_equal = id_first(&before.value)? == after;
    let undo = Some(DocumentChange::Replace {
        before: Document {
            id: before.id.clone(),
            value: after.clone(),
            version: None,
        },
        after: before.value.clone(),
    });
    let subject = subject(&before.id);
    if is_equal {
        return Ok(Step {
            command: None,
            text: None,
            subject,
            undo,
        });
    }
    let (condition, change) = match fields_only(before, &after)? {
        // The server reads an empty change as a document without fields.
        Some((condition, change)) if !change.is_empty() => (condition, Bson::Document(change)),
        _ => {
            let stage = doc! { "$replaceWith": { "$literal": to_document(&after)? } };
            (same_document(before)?, Bson::Array(vec![stage.into()]))
        }
    };
    let arguments = [condition.clone().into(), change.clone(), options().into()];
    let mut update = doc! { "q": condition, "u": change, "multi": false };
    update.extend(options());
    Ok(Step {
        text: Some(text(collection, "updateOne", &arguments)),
        command: Some(doc! { "update": collection, "updates": [update] }),
        subject,
        undo,
    })
}

/// Returns whether the command of an update compares the complete document.
pub(super) fn compares_document(before: &Document, after: &Data) -> bool {
    let fields = id_first(after).and_then(|after| fields_only(before, &after));
    fields.is_ok_and(|fields| fields.is_none())
}

/// Creates a condition and a change for only the fields that differ. Returns `None` if
/// an update of single fields cannot create the document `after`.
fn fields_only(before: &Document, after: &Data) -> Result<Option<(Fields, Fields)>, Error> {
    let (Some(old), Some(new)) = (before.value.fields(), after.fields()) else {
        return Ok(None);
    };
    // An update reads a point in a name as the path of an inner field.
    let is_plain = |name: &str| !name.is_empty() && !name.contains('.') && !name.starts_with('$');
    let mut comparisons = Vec::new();
    let (mut set, mut unset) = (Fields::new(), Fields::new());
    let mut added = Vec::new();
    for (name, value) in new {
        let previous = before.value.get(name);
        if previous == Some(value) {
            continue;
        }
        if !is_plain(name) {
            return Ok(None);
        }
        comparisons.push(match previous {
            Some(previous) => same_value(name, previous)?,
            None => {
                added.push(name.as_str());
                doc! { "$eq": [{ "$type": format!("${name}") }, "missing"] }
            }
        });
        set.insert(name.clone(), to_bson(value)?);
    }
    for (name, value) in old {
        if after.get(name).is_none() {
            if !is_plain(name) {
                return Ok(None);
            }
            comparisons.push(same_value(name, value)?);
            unset.insert(name.clone(), "");
        }
    }
    // The server appends new fields in the order of the alphabet, and it orders numbers
    // by their value.
    let is_number = |name: &&str| name.bytes().all(|byte| byte.is_ascii_digit());
    if added.len() > 1 && added.iter().any(is_number) {
        return Ok(None);
    }
    added.sort_unstable();
    let kept = old.iter().map(|(name, _)| name.as_str());
    let result = kept.filter(|name| after.get(name).is_some()).chain(added);
    let is_unique = old
        .iter()
        .map(|(name, _)| name)
        .collect::<HashSet<_>>()
        .len()
        == old.len();
    if !is_unique || !result.eq(new.iter().map(|(name, _)| name.as_str())) {
        return Ok(None);
    }
    let condition = doc! { ID: { "$eq": to_bson(&before.id)? }, "$expr": { "$and": comparisons } };
    let mut change = Fields::new();
    for (operator, fields) in [("$set", set), ("$unset", unset)] {
        if !fields.is_empty() {
            change.insert(operator, fields);
        }
    }
    Ok(Some((condition, change)))
}

/// Creates a condition for the exact value of a field. A usual condition would also match
/// an element of a list, and `null` would match a missing field.
fn same_value(name: &str, value: &Data) -> Result<Fields, Error> {
    Ok(doc! { "$eq": [format!("${name}"), { "$literal": to_bson(value)? }] })
}

/// Creates a condition for a document with exactly the same content. MongoDB 4.4 cannot
/// compare the complete document with `$eq`.
fn same_document(document: &Document) -> Result<Fields, Error> {
    let content = to_document(&document.value)?;
    let difference = doc! { "$cmp": ["$$ROOT", { "$literal": content }] };
    let comparison = doc! { "$eq": [difference, 0] };
    Ok(doc! { ID: { "$eq": to_bson(&document.id)? }, "$expr": comparison })
}

/// The rules for the comparison of texts. A collection can ignore the case otherwise.
fn options() -> Fields {
    doc! { "collation": { "locale": "simple" } }
}

/// Returns the document with the order of the fields that it has on the server.
fn id_first(value: &Data) -> Result<Data, Error> {
    let Data::Object(fields) = value else {
        return Err(Error::NotPossible(
            "A document consists of fields. Write it as { name: value }.".to_owned(),
        ));
    };
    let mut fields = fields.clone();
    move_id_first(&mut fields);
    Ok(Data::Object(fields))
}

/// Moves the identifier to the start, as the server does.
fn move_id_first(fields: &mut [(String, Data)]) {
    if let Some(position) = fields.iter().position(|(name, _)| name == ID) {
        fields[..=position].rotate_right(1);
    }
}

fn to_bson(value: &Data) -> Result<Bson, Error> {
    values::to_bson(value).map_err(Error::NotPossible)
}

fn to_document(value: &Data) -> Result<Fields, Error> {
    match to_bson(value)? {
        Bson::Document(document) => Ok(document),
        _ => Err(Error::NotPossible("A document needs fields.".to_owned())),
    }
}

/// Names a document in a message.
fn subject(id: &Data) -> String {
    format!("the document {}", id.to_text())
}

/// Writes a command in the language of the console.
fn text(collection: &str, operation: &str, arguments: &[Bson]) -> String {
    let arguments = arguments.iter().map(|argument| {
        let argument = values::from_bson(argument);
        argument.map_or_else(|error| error.to_string(), |value| value.to_text())
    });
    let arguments = arguments.collect::<Vec<_>>().join(", ");
    format!("{}.{operation}({arguments})", names::collection(collection))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orders() -> Place {
        Place::new(PlaceKind::Collection, ["shop", "orders"])
    }

    fn document(text: &str) -> Document {
        let value = Data::parse(text).unwrap();
        Document {
            id: value.get(ID).cloned().unwrap(),
            value,
            version: None,
        }
    }

    fn update(before: &str, after: &str) -> Step {
        let change = DocumentChange::Replace {
            before: document(before),
            after: Data::parse(after).unwrap(),
        };
        step(&orders(), &change).unwrap()
    }

    fn has_complete_comparison(before: &str, after: &str) -> bool {
        compares_document(&document(before), &Data::parse(after).unwrap())
    }

    /// Returns the arguments of the command without the options.
    fn arguments(step: &Step) -> String {
        let text = step.text.as_deref().unwrap();
        let text = text.strip_prefix("db.orders.updateOne(").unwrap();
        let options = r#", {"collation": {"locale": "simple"}})"#;
        text.strip_suffix(options).unwrap().to_owned()
    }

    #[test]
    fn only_the_changed_fields_are_in_the_command() {
        let step = update(
            r#"{"_id": 7, "a": 1, "b": [1, 2], "c": null, "d": "x"}"#,
            r#"{"_id": 7, "a": 1.5, "b": [1, 2], "d": "x", "e": null}"#,
        );
        let expected = concat!(
            r#"{"_id": {"$eq": 7}, "$expr": {"$and": ["#,
            r#"{"$eq": ["$a", {"$literal": 1}]}, "#,
            r#"{"$eq": [{"$type": "$e"}, "missing"]}, "#,
            r#"{"$eq": ["$c", {"$literal": null}]}]}}, "#,
            r#"{"$set": {"a": 1.5, "e": null}, "$unset": {"c": ""}}"#,
        );
        assert_eq!(arguments(&step), expected);
        assert_eq!(step.subject, "the document 7");
        let update = step.command.unwrap();
        let update = update.get_array("updates").unwrap()[0]
            .as_document()
            .unwrap();
        assert!(!update.get_bool("multi").unwrap());
        let collation = update.get_document("collation").unwrap();
        assert_eq!(collation, &doc! { "locale": "simple" });
    }

    #[test]
    fn a_difficult_change_replaces_the_document() {
        for (before, after) in [
            // The order of the fields is a part of the content.
            (
                r#"{"_id": 1, "a": 1, "b": 2}"#,
                r#"{"_id": 1, "b": 2, "a": 1}"#,
            ),
            (r#"{"_id": 1, "b": 2}"#, r#"{"_id": 1, "a": 1, "b": 2}"#),
            (r#"{"_id": 1}"#, r#"{"_id": 1, "b": 1, "a": 1}"#),
            (r#"{"_id": 1}"#, r#"{"_id": 1, "10": 1, "9": 1}"#),
            // An operator reads the names in another way.
            (r#"{"_id": 1, "a.b": 1}"#, r#"{"_id": 1, "a.b": 2}"#),
            (r#"{"_id": 1}"#, r#"{"_id": 1, "$a": 2}"#),
            (r#"{"_id": 1, "": 1}"#, r#"{"_id": 1}"#),
        ] {
            let step = update(before, after);
            let expected = format!(
                r#"{{"_id": {{"$eq": 1}}, "$expr": {{"$eq": [{{"$cmp": ["$$ROOT", {{"$literal": {before}}}]}}, 0]}}}}, [{{"$replaceWith": {{"$literal": {after}}}}}]"#
            );
            assert_eq!(arguments(&step), expected);
            assert!(has_complete_comparison(before, after), "{after}");
        }
        // An unchanged field with a point does not need the comparison of everything.
        let before = r#"{"_id": 1, "a.b": 1, "c": 1}"#;
        let after = r#"{"_id": 1, "a.b": 1, "c": 2, "d": 1, "e": 1}"#;
        assert!(arguments(&update(before, after)).contains("$set"));
        // The server keeps the identifier at the start.
        let moved = r#"{"a.b": 1, "c": 2, "_id": 1}"#;
        for after in [before, after, moved] {
            assert!(!has_complete_comparison(before, after), "{after}");
        }
    }

    #[test]
    fn the_identifier_stays_the_same() {
        let before = document(r#"{"_id": 1, "a": 1}"#);
        for after in [
            r#"{"_id": 2, "a": 1}"#,
            r#"{"a": 1}"#,
            r#"{"_id": 1.0, "a": 1}"#,
        ] {
            let (before, after) = (before.clone(), Data::parse(after).unwrap());
            let error = step(&orders(), &DocumentChange::Replace { before, after }).unwrap_err();
            assert!(error.to_string().contains("_id"), "{error}");
        }
        // The server keeps the identifier at the start, so another place is not a change.
        for after in [r#"{"_id": 1, "a": 1}"#, r#"{"a": 1, "_id": 1}"#] {
            let unchanged = update(r#"{"_id": 1, "a": 1}"#, after);
            assert_eq!((unchanged.command, unchanged.text), (None, None), "{after}");
        }
        let moved = update(r#"{"_id": 1, "a": 1}"#, r#"{"a": 2, "_id": 1}"#);
        assert!(arguments(&moved).contains(r#"{"$set": {"a": 2}}"#));
    }

    #[test]
    fn every_change_has_an_opposite() {
        let insert = DocumentChange::Insert(Data::parse(r#"{"_id": 1, "a": 1}"#).unwrap());
        let undo = step(&orders(), &insert).unwrap().undo.unwrap();
        let DocumentChange::Delete(document) = &undo else {
            panic!("{undo:?}");
        };
        assert_eq!(document.id, Data::integer(1));
        assert_eq!(step(&orders(), &undo).unwrap().undo, Some(insert));

        let change = update(r#"{"_id": 1, "a": 1}"#, r#"{"_id": 1, "b": 1}"#).undo;
        let back = step(&orders(), &change.unwrap()).unwrap();
        assert!(
            back.text
                .unwrap()
                .contains(r#"{"$set": {"a": 1}, "$unset": {"b": ""}}"#)
        );
    }

    #[test]
    fn a_place_limits_the_changes() {
        let insert = [DocumentChange::Insert(Data::Object(Vec::new()))];
        let delete = [DocumentChange::Delete(document(r#"{"_id": 1}"#))];
        let place = |kind| Place::new(kind, ["shop", "orders"]);
        assert!(check(&place(PlaceKind::Collection), &delete).is_ok());
        assert!(check(&place(PlaceKind::TimeSeries), &insert).is_ok());
        assert!(check(&place(PlaceKind::TimeSeries), &delete).is_err());
        assert!(check(&place(PlaceKind::View), &insert).is_err());
        let text = DocumentChange::Insert(Data::text("x"));
        assert!(step(&orders(), &text).is_err());
    }

    #[test]
    fn every_kind_of_change_has_a_command() {
        let changes = [
            DocumentChange::Insert(Data::parse("{a: 'x', _id: 1}").unwrap()),
            DocumentChange::Replace {
                before: document(r#"{"_id": 1, "a": "x"}"#),
                after: Data::parse("{_id: 1, a: 'y'}").unwrap(),
            },
            // A change without a difference has no command.
            DocumentChange::Replace {
                before: document(r#"{"_id": 1, "a": "y"}"#),
                after: Data::parse("{_id: 1, a: 'y'}").unwrap(),
            },
            DocumentChange::Delete(document(r#"{"_id": 1, "a": "y"}"#)),
        ];
        assert_eq!(
            write_changes(&orders(), &changes).unwrap(),
            [
                r#"db.orders.insertOne({"_id": 1, "a": "x"})"#,
                concat!(
                    r#"db.orders.updateOne({"_id": {"$eq": 1}, "$expr": {"$and": ["#,
                    r#"{"$eq": ["$a", {"$literal": "x"}]}]}}, "#,
                    r#"{"$set": {"a": "y"}}, {"collation": {"locale": "simple"}})"#,
                ),
                concat!(
                    r#"db.orders.deleteOne({"_id": {"$eq": 1}, "$expr": {"$eq": ["#,
                    r#"{"$cmp": ["$$ROOT", {"$literal": {"_id": 1, "a": "y"}}]}, 0]}}, "#,
                    r#"{"collation": {"locale": "simple"}})"#,
                ),
            ]
        );
        let view = Place::new(PlaceKind::View, ["shop", "totals"]);
        assert!(write_changes(&view, &changes[..1]).is_err());
    }

    #[test]
    fn a_new_document_gets_its_identifier_before_the_review() {
        let parse = |text: &str| Data::parse(text).unwrap();
        let new = settle(parse("{ a: 1 }"), true).unwrap();
        let id = new.get(ID).unwrap().clone();
        assert_eq!(id.type_name(), "ObjectId");
        assert_eq!(new.fields().unwrap()[0].0, ID);
        // The identifier stays after another change of the new document.
        assert_eq!(settle(new.clone(), true).unwrap(), new);
        let plan = step(&orders(), &DocumentChange::Insert(new)).unwrap();
        let expected = format!(
            r#"db.orders.insertOne({{"_id": {}, "a": 1}})"#,
            id.to_text()
        );
        assert_eq!(plan.text.unwrap(), expected);
        // The user can choose another identifier, and also null.
        let null = parse("{ _id: null }");
        assert_eq!(settle(null.clone(), true).unwrap(), null);
        // The identifier gets the place that it has on the server.
        for is_new in [false, true] {
            let settled = settle(parse("{ a: 1, _id: 7, b: 2 }"), is_new).unwrap();
            assert_eq!(settled, parse("{ _id: 7, a: 1, b: 2 }"));
        }
        // An existing document cannot get another identifier.
        assert_eq!(settle(parse("{ a: 1 }"), false).unwrap(), parse("{ a: 1 }"));
    }

    #[test]
    fn a_new_document_needs_its_identifier() {
        let insert = DocumentChange::Insert(Data::parse("{ a: 1 }").unwrap());
        for change in [settled(&insert).unwrap(), insert] {
            let error = step(&orders(), &change).unwrap_err();
            assert_eq!(error, Error::NotPossible(NO_ID.to_owned()));
        }
    }

    #[test]
    fn a_change_calculates_its_values_once() {
        let new = "{ _id: ObjectId(), a: ISODate(), b: [new Date(), { c: UUID() }], d: DBRef('x', ObjectId()) }";
        let insert = DocumentChange::Insert(Data::parse(new).unwrap());
        let after = new.replace("_id: ObjectId()", "_id: 1");
        let replace = DocumentChange::Replace {
            before: document("{ _id: 1, a: 1 }"),
            after: Data::parse(&after).unwrap(),
        };
        for change in [insert, replace] {
            let change = settled(&change).unwrap();
            assert_eq!(settled(&change).unwrap(), change);
            let [first, second] = [(); 2].map(|()| step(&orders(), &change).unwrap());
            assert!(!first.text.as_deref().unwrap().contains("()"));
            assert_eq!(first.text, second.text);
            assert_eq!(first.command, second.command);
            let stored = match (&change, first.undo.unwrap()) {
                (DocumentChange::Insert(value), DocumentChange::Delete(document)) => {
                    assert_eq!(&document.value, value);
                    document.value
                }
                (DocumentChange::Replace { after, .. }, DocumentChange::Replace { before, .. }) => {
                    assert_eq!(&before.value, after);
                    before.value
                }
                other => panic!("{other:?}"),
            };
            // The condition of the reversal contains the value that the server received.
            let written = values::from_bson(&to_bson(&stored).unwrap()).unwrap();
            assert_eq!(written, stored);
        }
    }

    #[test]
    fn some_changes_have_no_reversal() {
        let heat = Place::new(PlaceKind::TimeSeries, ["shop", "heat"]);
        let insert = |text: &str| DocumentChange::Insert(Data::parse(text).unwrap());
        assert_eq!(step(&heat, &insert("{ _id: 1 }")).unwrap().undo, None);
        let has_undo = |change: DocumentChange| step(&orders(), &change).unwrap().undo.is_some();
        for (value, expected) in [
            ("Timestamp(0, 0)", false),
            ("Timestamp({ t: 0, i: 0 })", false),
            ("Timestamp(0, 1)", true),
            ("Timestamp(1, 0)", true),
            // The server replaces only the outermost fields.
            ("{ b: Timestamp(0, 0) }", true),
            ("[Timestamp(0, 0)]", true),
        ] {
            let text = format!("{{ _id: 1, a: {value} }}");
            assert_eq!(has_undo(insert(&text)), expected, "{text}");
            assert_eq!(has_undo(DocumentChange::Delete(document(&text))), expected);
            for (before, after) in [("{ _id: 1 }", text.as_str()), (&text, "{ _id: 1 }")] {
                let change = DocumentChange::Replace {
                    before: document(before),
                    after: Data::parse(after).unwrap(),
                };
                assert_eq!(has_undo(change), expected, "{text}");
            }
        }
    }
}
