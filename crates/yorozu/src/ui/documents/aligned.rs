//! Values that the user writes in another way than the server.
//!
//! The server stores the same value for several texts. Cassandra accepts a date without a time,
//! for example, and returns the complete time. The connection decides which texts are the same.

use yorozu_core::{Data, DataStore, Document, DocumentChange, Place};

use super::{
    columns::has_key_fields,
    documents,
    pending::{Change, with_value},
    reading::Stored,
};
use crate::ui::changes::{align, changed_fields};

/// Returns the new content of a document without the differences that have no effect. The
/// fields of DynamoDB and of Cassandra have no order, for example.
pub(super) fn aligned(store: &DataStore, place: &Place, before: &Document, after: Data) -> Data {
    let kind = store.kind();
    if !has_key_fields(kind) {
        return after;
    }
    let after = align(kind, after, &before.value);
    let has_effect = |name: &str| {
        let change = DocumentChange::Replace {
            before: before.clone(),
            after: with_value(&before.value, name, after.get(name).cloned()),
        };
        // The list explains the reason of a refusal later.
        let plan = documents(store).and_then(|all| all.plan(place, &[change]));
        plan.map_or(true, |plan| !plan.commands.is_empty())
    };
    let names = changed_fields(&before.value, &after).into_iter();
    let same: Vec<(String, Data)> = names
        .filter_map(|name| Some((name.to_owned(), before.value.get(name)?.clone())))
        .filter(|(name, _)| !has_effect(name))
        .collect();
    same.into_iter().fold(after, |after, (name, value)| {
        with_value(&after, &name, Some(value))
    })
}

/// Returns a change with the texts of the document on the server.
pub(super) fn aligned_change(
    store: &DataStore,
    place: &Place,
    present: &Document,
    change: &Change,
) -> Change {
    let aligned = |value: &Data| aligned(store, place, present, value.clone()).into();
    match change {
        Change::Added { number, value } => Change::Added {
            number: *number,
            value: aligned(value),
        },
        Change::Updated { before, after } => Change::Updated {
            before: before.clone(),
            after: aligned(after),
        },
        Change::Deleted { .. } => change.clone(),
    }
}

/// Returns the document with the key of a new one, if the user wrote the key in another way.
pub(super) fn find_key<'a>(
    store: &DataStore,
    place: &Place,
    keys: &[&str],
    value: &Data,
    stored: &'a [Stored],
) -> Option<&'a Stored> {
    if !has_key_fields(store.kind()) || keys.is_empty() {
        return None;
    }
    stored.iter().find(|stored| {
        let document = &*stored.document;
        let with_key = keys.iter().fold(document.value.clone(), |content, name| {
            with_value(&content, name, value.get(name).cloned())
        });
        aligned(store, place, document, with_key) == document.value
    })
}
