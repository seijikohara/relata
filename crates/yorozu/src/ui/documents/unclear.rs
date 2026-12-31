//! Finds the changes that the server has, after it did not confirm them.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{Context, Window};
use yorozu_core::{Data, Document, StoreKind, field};

use super::{
    DocumentsTab,
    columns::{ADDRESS, ID},
    edits::Origin,
    pending::{Change, Key},
};
use crate::{
    format,
    ui::{
        changes::{changed_fields, stored_form},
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

/// Compares a change with the document on the server.
fn find(kind: StoreKind, change: &Change, present: Option<&Document>) -> Finding {
    let Some(present) = present else {
        return Finding::Unknown;
    };
    let comparable = |value: &Data| comparable(kind, value);
    let content = comparable(&present.value);
    let finding = match change {
        Change::Added { value, .. } if comparable(value) == content => Finding::Present,
        Change::Added { .. } => Finding::Unknown,
        Change::Updated { before, after } => {
            find_update(&comparable(&before.value), &comparable(after), &content)
        }
        Change::Deleted { .. } => Finding::Absent,
    };
    match finding {
        // A search shows the earlier content until the server refreshes the index, so the
        // server can have the change already.
        Finding::Absent if kind == StoreKind::Search => Finding::Unknown,
        finding => finding,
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
    let mut value = stored_form(value).into_owned();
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

/// Returns the row that a change has after the server performed it.
fn stored_key(change: &Change) -> Option<Key> {
    match change {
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
    /// Compares the changes with the documents after an answer without a clear end. The function
    /// removes the changes that the server has, and informs the user.
    pub(super) fn resolve_unclear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The server receives the changes now, and its answer counts the changes of the list.
        if self.writing.is_some() || self.content.is_outdated || !self.pending.is_unclear() {
            return;
        }
        let documents = self.content.documents.iter();
        let documents: HashMap<Key, Arc<Document>> = documents
            .map(|stored| (stored.key.clone(), stored.document.clone()))
            .collect();
        let kind = self.store.kind();
        let present =
            |change: &Change| stored_key(change).and_then(|key| documents.get(&key).cloned());
        let found = self
            .pending
            .resolve(|change| find(kind, change, present(change).as_deref()));
        if found.is_empty() {
            return;
        }
        for change in &found {
            if let (Some(key), Some(document)) = (stored_key(change), present(change)) {
                self.follow_change(change, &key, &document, cx);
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
        let (Change::Added { value, .. } | Change::Updated { after: value, .. }) = change else {
            return;
        };
        let kind = self.store.kind();
        let before = if comparable(kind, value) == comparable(kind, &document.value) {
            document.clone()
        } else {
            // Another user changed other fields.
            Arc::new(Document {
                value: (**value).clone(),
                ..(**document).clone()
            })
        };
        let earlier = change.key();
        let field = self.field.as_mut().map(|field| &mut field.origin);
        let origins: [Option<&mut Origin>; 2] = [field, self.panel.origin_mut()];
        for origin in origins.into_iter().flatten() {
            if origin.key == earlier {
                origin.key = key.clone();
                origin.before = Some(before.clone());
            }
        }
        self.grid
            .update(cx, |grid, cx| grid.rename(&earlier, key, cx));
    }
}

#[cfg(test)]
mod tests {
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
