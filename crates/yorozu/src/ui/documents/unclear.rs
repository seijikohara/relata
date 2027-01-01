//! Finds the changes that the server has, after it did not confirm them.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{Context, Window};
use yorozu_core::{Data, DataStore, Document, Place, PlaceKind, StoreKind, field};

use super::{
    DocumentsTab,
    aligned::{aligned_change, find_key},
    columns::{ADDRESS, ID, INDEX, ROUTING, has_key_fields},
    documents,
    grid::Body,
    pending::{Change, Key},
    reading::Stored,
};
use crate::{
    format,
    ui::{
        changes::{changed_fields, sorted, stored_form},
        notices,
    },
};

/// What a document on the server tells about a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Finding {
    /// The server has the change.
    Present,
    /// The server has the earlier content.
    Absent,
    /// The documents do not tell it. A missing document proves nothing, because another page
    /// or the condition of the user can hide it.
    Unknown,
}

/// Compares a change with the document on the server. The comparison ignores the differences
/// without an effect.
fn compare(store: &DataStore, place: &Place, change: &Change, document: &Document) -> Finding {
    let change = aligned_change(store, place, document, change);
    match &change {
        Change::Added { .. } => {
            let document = own_version(store, place, document);
            find(store.kind(), &change, Some(&document))
        }
        _ => find(store.kind(), &change, Some(document)),
    }
}

/// Returns a document without the values that it shares with other ones. A new row has the static
/// values of its partition, which the user did not write.
fn own_version(store: &DataStore, place: &Place, document: &Document) -> Document {
    let own = documents(store).map(|all| all.copy(place, &document.value));
    Document {
        value: own.unwrap_or_else(|_| document.value.clone()),
        ..document.clone()
    }
}

/// Compares a change with the content that the server has.
fn find(kind: StoreKind, change: &Change, present: Option<&Document>) -> Finding {
    let Some(present) = present else {
        return Finding::Unknown;
    };
    let comparable = |value: &Data| comparable(kind, value);
    let content = comparable(&present.value);
    let finding = match change {
        // The address of a document has parts that the change does not always tell.
        Change::Added { value, .. } if kind == StoreKind::Search => {
            match content_of(value) == content_of(&present.value) {
                true => Finding::Present,
                false => Finding::Unknown,
            }
        }
        Change::Added { value, .. } if comparable(value) == content => Finding::Present,
        Change::Added { .. } => Finding::Unknown,
        Change::Updated { before, after } => {
            find_update(&comparable(&before.value), &comparable(after), &content)
        }
        Change::Deleted { .. } => Finding::Absent,
    };
    match (finding, kind) {
        // A search shows the earlier content until the server refreshes the index, so the
        // server can have the change already. Cassandra can complete a conditional statement
        // after the end of the time for its answer.
        (Finding::Absent, StoreKind::Search | StoreKind::Cassandra) => Finding::Unknown,
        (finding, _) => finding,
    }
}

/// The server refuses a change only if another user changed the same fields. The comparison uses
/// the same fields for this reason. A change of the order replaces the complete document.
fn find_update(before: &Data, after: &Data, present: &Data) -> Finding {
    let names = changed_fields(before, after);
    let has_order = !names.is_empty() && keeps_order(before, after);
    let value = |data: &'_ Data, name: &str| {
        let fields = data.fields();
        fields.and_then(|fields| field(fields, name).cloned())
    };
    let is_same = |content: &Data| {
        if has_order {
            let mut names = names.iter();
            names.all(|name| value(content, name) == value(present, name))
        } else {
            content == present
        }
    };
    if is_same(after) {
        Finding::Present
    } else if is_same(before) {
        Finding::Absent
    } else {
        Finding::Unknown
    }
}

/// Returns whether the fields that both contents have are in the same order.
fn keeps_order(before: &Data, after: &Data) -> bool {
    let common = |one: &Data, other: &Data| -> Vec<String> {
        let names = one.fields().into_iter().flatten().map(|(name, _)| name);
        let other = other.fields();
        names
            .filter(|name| other.is_some_and(|other| field(other, name).is_some()))
            .cloned()
            .collect()
    };
    common(before, after) == common(after, before)
}

/// Returns the content as the server writes it. The user can write a number with other digits,
/// and the fields in another order.
fn comparable(kind: StoreKind, value: &Data) -> Data {
    let mut value = stored_form(kind, value).into_owned();
    if has_key_fields(kind) {
        // A server can write a number with other digits, such as 1.5 for 1.50. The result then
        // stays unclear, because other digits can also be another change.
        return sorted(&value);
    }
    if kind == StoreKind::Search {
        // The connection puts the address at the start. The server keeps the text of the numbers,
        // so two numbers with many digits stay different.
        if let Data::Object(fields) = &mut value {
            let position = |name: &str| ADDRESS.iter().position(|field| *field == name);
            fields.sort_by_key(|(name, _)| position(name).unwrap_or(ADDRESS.len()));
        }
        return value;
    }
    match &mut value {
        // MongoDB moves the identifier to the start.
        Data::Object(fields) => fields.sort_by_key(|(name, _)| name != ID),
        Data::Node(node) => {
            node.properties.sort_by(|one, other| one.0.cmp(&other.0));
            node.labels.sort();
        }
        Data::Relationship(relationship) => {
            let properties = &mut relationship.properties;
            properties.sort_by(|one, other| one.0.cmp(&other.0));
        }
        _ => {}
    }
    write_numbers(&mut value);
    value
}

/// Writes the floating-point numbers with the shortest text. The other numbers keep their type
/// and their digits.
fn write_numbers(value: &mut Data) {
    match value {
        Data::Number(text) if text.contains(['.', 'e', 'E']) => {
            if let Ok(number) = text.parse::<f64>() {
                *text = format!("{number:?}");
            }
        }
        Data::Array(items) => items.iter_mut().for_each(write_numbers),
        Data::Object(fields) => write_fields(fields),
        Data::Node(node) => write_fields(&mut node.properties),
        Data::Relationship(relationship) => write_fields(&mut relationship.properties),
        _ => {}
    }
}

fn write_fields(fields: &mut [(String, Data)]) {
    for (_, value) in fields {
        write_numbers(value);
    }
}

/// Returns the fields of a document of a search engine without its address.
fn content_of(value: &Data) -> Vec<&(String, Data)> {
    let fields = value.fields().into_iter().flatten();
    fields
        .filter(|(name, _)| !ADDRESS.contains(&name.as_str()))
        .collect()
}

/// Returns a part of the address of a document.
fn part<'a>(value: &'a Data, name: &str) -> Option<&'a str> {
    value.get(name).and_then(Data::as_text)
}

/// Returns the document that a search engine stored for a new one. The new document does not
/// always tell its index and its routing, because an alias can add both. An alias adds no routing
/// to a document with the name of an index. A data stream always chooses the index. Several
/// indexes can contain the same `_id`, so the content decides.
///
/// `earlier` contains the documents from before the request, so none of them is the new one.
/// The function returns `None` if several other documents fit.
fn find_added<'a>(
    value: &Data,
    place: PlaceKind,
    earlier: &[Arc<Document>],
    documents: &'a [Stored],
) -> Option<&'a Stored> {
    let [index, id, routing] = ADDRESS.map(|name| part(value, name));
    let index = index.filter(|_| place != PlaceKind::DataStream);
    let can_add_routing = place == PlaceKind::Alias && index.is_none() && routing.is_none();
    // A document with another version replaced the earlier one.
    let is_earlier = |document: &Document| {
        let mut earlier = earlier.iter();
        earlier.any(|known| known.id == document.id && known.version == document.version)
    };
    let mut found = documents.iter().filter(|stored| {
        let document = &stored.document.value;
        let other = part(document, INDEX);
        // A document of an index does not contain the name of the index.
        let has_index = index.is_none() || other.is_none() || other == index;
        has_index
            && id.is_some()
            && part(document, ID) == id
            && (can_add_routing || part(document, ROUTING) == routing)
            && content_of(document) == content_of(value)
            && !is_earlier(&stored.document)
    });
    found.next().filter(|_| found.next().is_none())
}

/// Returns the row that a change has after the server performed it. `keys` contains the names of
/// the fields that identify a document.
fn stored_key(kind: StoreKind, keys: &[&str], change: &Change) -> Option<Key> {
    match change {
        Change::Added { value, .. } if has_key_fields(kind) => {
            let part = |name: &&str| Some(((*name).to_owned(), value.get(name)?.clone()));
            let key: Option<Vec<_>> = keys.iter().map(part).collect();
            let key = key.filter(|key| !key.is_empty())?;
            Some(Key::Stored(Data::Object(key).to_text()))
        }
        // Neo4j assigns the identifier, so the change does not tell it.
        Change::Added { value, .. } => value.get(ID).map(|id| Key::Stored(id.to_text())),
        _ => Some(change.key()),
    }
}

/// Returns the title and the text about the changes that the server has.
fn describe(found: usize, remaining: usize) -> (String, String) {
    let title = format!("The server already has {}", format::count(found, "change"));
    let text = match remaining {
        0 => "The list has no more changes.".to_owned(),
        1 => "1 change remains in the list.".to_owned(),
        _ => format!("{} remain in the list.", format::count(remaining, "change")),
    };
    (title, text)
}

impl DocumentsTab {
    /// Remembers the documents that the table has before the server gets the changes. The other
    /// databases find a new document by its complete identifier.
    pub(super) fn remember_earlier(&mut self) {
        if self.store.kind() != StoreKind::Search {
            return;
        }
        let documents = &self.content.documents;
        self.pending.remember_earlier(|value| {
            let id = part(value, ID);
            let documents = documents.iter().map(|stored| &stored.document);
            documents
                .filter(|document| part(&document.value, ID) == id)
                .cloned()
                .collect()
        });
    }

    /// Compares the changes with the documents after an answer without a clear end. The function
    /// removes the changes that the server has, and informs the user.
    pub(super) fn resolve_unclear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The server receives the changes now, and its answer counts the changes of the list.
        if self.writing.is_some() || self.content.is_outdated || !self.pending.is_unclear() {
            return;
        }
        let kind = self.store.kind();
        let documents = &self.content.documents;
        let rows: HashMap<&Key, &Stored> = documents
            .iter()
            .map(|stored| (&stored.key, stored))
            .collect();
        let (store, place) = (&*self.store, &self.place);
        let keys: Vec<&str> = self.content.columns.keys().collect();
        let present = |change: &Change, earlier: &[Arc<Document>]| match change {
            Change::Added { value, .. } if kind == StoreKind::Search => {
                find_added(value, place.kind, earlier, documents)
            }
            _ => {
                let key = stored_key(kind, &keys, change);
                let stored = key.and_then(|key| rows.get(&key).copied());
                match change {
                    Change::Added { value, .. } if stored.is_none() => {
                        find_key(store, place, &keys, value, documents)
                    }
                    _ => stored,
                }
            }
        };
        let found = self
            .pending
            .resolve(|change, earlier| match present(change, earlier) {
                Some(stored) => compare(store, place, change, &stored.document),
                None => find(kind, change, None),
            });
        if found.is_empty() {
            return;
        }
        let rows: Vec<Option<Stored>> = found
            .iter()
            .map(|change| present(change, self.pending.earlier(change)).cloned())
            .collect();
        for (change, stored) in found.iter().zip(rows) {
            if let Some(stored) = stored {
                let change = aligned_change(&self.store, &self.place, &stored.document, change);
                self.follow_change(&change, &stored.key, &stored.document, cx);
            }
        }
        let (title, text) = describe(found.len(), self.pending.changes().len());
        notices::inform(title, text, window, cx);
    }

    /// Connects the open editors and the row of a change with the document on the server. A
    /// later edit then starts from the content that the user sees.
    fn follow_change(
        &mut self,
        change: &Change,
        key: &Key,
        document: &Arc<Document>,
        cx: &mut Context<Self>,
    ) {
        let kind = self.store.kind();
        let before = match change {
            Change::Added { .. } => document.clone(),
            Change::Updated { after, .. }
                if comparable(kind, after) == comparable(kind, &document.value) =>
            {
                document.clone()
            }
            // Another user changed other fields.
            Change::Updated { after, .. } => Arc::new(Document {
                value: (**after).clone(),
                ..(**document).clone()
            }),
            Change::Deleted { .. } => return,
        };
        // The server adds values to a new document, such as the parts of its address and the
        // static values of its partition. An edit must not remove them. A field keeps all other
        // values, but the text of the user does not have the added ones.
        let is_new = matches!(change, Change::Added { .. });
        let earlier = change.key();
        if let Some(field) = &mut self.field
            && field.origin.key == earlier
        {
            field.origin.key = key.clone();
            field.origin.before = Some(before.clone());
            if is_new {
                field.origin.value = Body::Stored(before.clone());
            }
        }
        if let Some(origin) = self.panel.origin_mut()
            && origin.key == earlier
        {
            origin.key = key.clone();
            origin.before = Some(match is_new {
                true => Arc::new(own_version(&self.store, &self.place, &before)),
                false => before,
            });
        }
        self.grid
            .update(cx, |grid, cx| grid.rename(&earlier, key, cx));
    }
}

#[cfg(test)]
mod tests {
    use std::cell::OnceCell;

    use super::*;

    /// Compares a change with a document of MongoDB.
    fn find(change: &Change, present: Option<&Document>) -> Finding {
        super::find(StoreKind::MongoDb, change, present)
    }

    fn data(text: &str) -> Data {
        Data::parse(text).unwrap()
    }

    fn document(text: &str) -> Document {
        let value = data(text);
        Document {
            id: value.get(ID).unwrap().clone(),
            value,
            version: None,
        }
    }

    fn update(before: &str, after: &str) -> Change {
        Change::Updated {
            before: document(before).into(),
            after: data(after).into(),
        }
    }

    #[test]
    fn an_update_compares_the_fields_that_the_user_changed() {
        let change = update("{_id: 1, a: 1, b: 1}", "{_id: 1, a: 2, b: 1}");
        let of = |text: &str| find(&change, Some(&document(text)));
        assert_eq!(of("{_id: 1, a: 2, b: 1}"), Finding::Present);
        assert_eq!(of("{_id: 1, a: 1, b: 1}"), Finding::Absent);
        assert_eq!(of("{_id: 1, a: 3, b: 1}"), Finding::Unknown);
        assert_eq!(of("{_id: 1, b: 1}"), Finding::Unknown);
        // Another user can change the other fields.
        assert_eq!(of("{_id: 1, a: 2, b: 5}"), Finding::Present);
        assert_eq!(of("{_id: 1, a: 1, c: 5}"), Finding::Absent);
        assert_eq!(find(&change, None), Finding::Unknown);
    }

    #[test]
    fn a_number_has_its_type_but_not_its_digits() {
        let change = update("{_id: 1, a: 1}", "{_id: 1, a: 1.50, b: [2.0]}");
        let of = |text: &str| find(&change, Some(&document(text)));
        assert_eq!(of("{_id: 1, a: 1.5, b: [2.0]}"), Finding::Present);
        assert_eq!(of("{_id: 1, a: 1.5, b: [2]}"), Finding::Unknown);
        assert_eq!(of("{_id: 1, a: 1.0}"), Finding::Unknown);
    }

    #[test]
    fn a_search_engine_keeps_all_digits() {
        let content = |last: u8| format!("{{_id: 1, a: 0.1234567890123456789{last}, b: 1}}");
        let change = update(&content(1), &content(2));
        let of = |text: &str| super::find(StoreKind::Search, &change, Some(&document(text)));
        assert_eq!(of(&content(2)), Finding::Present);
        // Another user wrote the third number.
        assert_eq!(of(&content(3)), Finding::Unknown);
        // The user can write the identifier at another position.
        let new = Change::Added {
            number: 1,
            value: data("{a: 1, _id: 7}").into(),
        };
        let of = |text: &str| super::find(StoreKind::Search, &new, Some(&document(text)));
        assert_eq!(of("{_id: 7, a: 1}"), Finding::Present);
        assert_eq!(of("{_id: 7, a: 1.0}"), Finding::Unknown);
    }

    #[test]
    fn a_search_engine_adds_parts_of_the_address() {
        let stored = |text: &str| {
            // The address identifies the document.
            let document = Arc::new(Document {
                id: data(text),
                ..document(text)
            });
            Stored {
                key: Key::of(&document),
                document,
                refusal: OnceCell::new(),
            }
        };
        let documents = [
            r#"{_index: "one", _id: "7", a: 1}"#,
            r#"{_index: "two", _id: "7", a: 1}"#,
            r#"{_index: "one", _id: "8", a: 1}"#,
            r#"{_index: "two", _id: "8", a: 2}"#,
            r#"{_index: "two", _id: "8", _routing: "r", a: 3}"#,
        ]
        .map(stored);
        let find = |text: &str, place, earlier: &[usize]| {
            let earlier: Vec<Arc<Document>> = earlier
                .iter()
                .map(|position| documents[*position].document.clone())
                .collect();
            let found = find_added(&data(text), place, &earlier, &documents)?;
            documents
                .iter()
                .position(|stored| std::ptr::eq(stored, found))
        };
        let of = |text: &str| find(text, PlaceKind::Alias, &[]);
        assert_eq!(of(r#"{_id: "8", a: 1}"#), Some(2));
        assert_eq!(of(r#"{a: 2, _id: "8", _routing: null}"#), Some(3));
        assert_eq!(of(r#"{_id: "8", _routing: "r", a: 3}"#), Some(4));
        assert_eq!(of(r#"{_index: "two", _id: "7", a: 1}"#), Some(1));
        // An alias can add a routing, but not to a change with the name of an index.
        assert_eq!(of(r#"{_id: "8", a: 3}"#), Some(4));
        assert_eq!(of(r#"{_index: "two", _id: "8", a: 3}"#), None);
        assert_eq!(find(r#"{_id: "8", a: 3}"#, PlaceKind::Index, &[]), None);
        // Only a data stream selects another index than the change.
        let other = r#"{_index: "three", _id: "8", a: 1}"#;
        assert_eq!(find(other, PlaceKind::DataStream, &[]), Some(2));
        // The table had one of the documents before the request.
        let seven = r#"{_id: "7", a: 1}"#;
        assert_eq!(find(seven, PlaceKind::Alias, &[0]), Some(1));
        assert_eq!(find(seven, PlaceKind::Alias, &[0, 1]), None);
        // Two documents fit, or none does.
        for text in [
            r#"{_id: "7", a: 1}"#,
            r#"{_id: "8", _routing: "q", a: 3}"#,
            r#"{_index: "three", _id: "7", a: 1}"#,
            r#"{_id: "7", a: 5}"#,
            "{a: 1}",
        ] {
            assert_eq!(of(text), None, "{text}");
        }
    }

    #[test]
    fn a_search_can_show_the_content_from_before_a_change() {
        let before = document("{_id: 1, a: 1}");
        let changes = [
            update("{_id: 1, a: 1}", "{_id: 1, a: 2}"),
            Change::Deleted {
                before: before.clone().into(),
            },
        ];
        for change in changes {
            assert_eq!(find(&change, Some(&before)), Finding::Absent);
            let finding = super::find(StoreKind::Search, &change, Some(&before));
            assert_eq!(finding, Finding::Unknown);
        }
    }

    #[test]
    fn a_change_of_the_order_compares_the_complete_document() {
        let change = update("{_id: 1, a: 1, b: 1}", "{_id: 1, b: 1, a: 1}");
        let of = |text: &str| find(&change, Some(&document(text)));
        assert_eq!(of("{_id: 1, b: 1, a: 1}"), Finding::Present);
        assert_eq!(of("{_id: 1, a: 1, b: 1}"), Finding::Absent);
        assert_eq!(of("{_id: 1, b: 1, a: 1, c: 1}"), Finding::Unknown);
    }

    #[test]
    fn a_new_document_needs_the_same_content() {
        let change = Change::Added {
            number: 1,
            value: data("{a: 1, _id: 7}").into(),
        };
        let stored_key = |change| stored_key(StoreKind::MongoDb, &["_id"], change);
        assert_eq!(stored_key(&change), Some(Key::Stored("7".to_owned())));
        let of = |text: &str| find(&change, Some(&document(text)));
        assert_eq!(of("{_id: 7, a: 1}"), Finding::Present);
        assert_eq!(of("{_id: 7, a: 2}"), Finding::Unknown);
        let without = Change::Added {
            number: 1,
            value: data("{a: 1}").into(),
        };
        assert_eq!(stored_key(&without), None);
    }

    #[test]
    fn an_item_has_no_order() {
        let find = |kind, change: &Change, text: &str| {
            let value = data(text);
            let id = Data::Object(vec![("id".to_owned(), value.get("id").unwrap().clone())]);
            let document = Document {
                id,
                value,
                version: None,
            };
            super::find(kind, change, Some(&document))
        };
        let new = |text: &str| Change::Added {
            number: 1,
            value: data(text).into(),
        };
        let item = new(r#"{n: 1.50, tags: StringSet(["b", "a"]), id: "7", note: null}"#);
        let keys = ["id"];
        assert_eq!(
            stored_key(StoreKind::DynamoDb, &keys, &item),
            Some(Key::Stored(r#"{"id": "7"}"#.to_owned()))
        );
        assert_eq!(
            stored_key(StoreKind::DynamoDb, &["id", "sort"], &item),
            None
        );
        assert_eq!(stored_key(StoreKind::DynamoDb, &[], &item), None);
        let of = |text: &str| find(StoreKind::DynamoDb, &item, text);
        assert_eq!(
            of(r#"{id: "7", n: 1.50, note: null, tags: StringSet(["a", "b"])}"#),
            Finding::Present
        );
        // Other digits can be another change, so the app does not decide.
        assert_eq!(
            of(r#"{id: "7", n: 1.5, note: null, tags: StringSet(["a", "b"])}"#),
            Finding::Unknown
        );
        // In DynamoDB, NULL is a value.
        assert_eq!(
            of(r#"{id: "7", n: 1.50, tags: StringSet(["a", "b"])}"#),
            Finding::Unknown
        );
        // In Cassandra, null is a missing value.
        let row = new(r#"{total: 1, id: "7"}"#);
        let of = |text: &str| find(StoreKind::Cassandra, &row, text);
        assert_eq!(of(r#"{id: "7", note: null, total: 1}"#), Finding::Present);
        assert_eq!(of(r#"{id: "7", note: "x", total: 1}"#), Finding::Unknown);

        let change = update("{_id: 1, a: {x: 1, y: 2}}", "{_id: 1, a: {y: 5, x: 1}}");
        let of = |text: &str| super::find(StoreKind::DynamoDb, &change, Some(&document(text)));
        assert_eq!(of("{_id: 1, a: {x: 1, y: 5}}"), Finding::Present);
        assert_eq!(of("{_id: 1, b: 1, a: {y: 2, x: 1}}"), Finding::Absent);
    }

    #[test]
    fn a_document_that_exists_is_not_deleted() {
        let before = document("{_id: 1, a: 1}");
        let change = Change::Deleted {
            before: before.clone().into(),
        };
        assert_eq!(find(&change, Some(&before)), Finding::Absent);
        assert_eq!(find(&change, None), Finding::Unknown);
    }

    #[test]
    fn the_notice_counts_the_changes() {
        let texts = |found, remaining| {
            let (title, text) = describe(found, remaining);
            format!("{title}. {text}")
        };
        assert_eq!(
            texts(1, 2),
            "The server already has 1 change. 2 changes remain in the list."
        );
        assert_eq!(
            texts(2, 1),
            "The server already has 2 changes. 1 change remains in the list."
        );
        assert!(texts(1, 0).ends_with("The list has no more changes."));
    }
}
