use super::*;

fn name() -> KeyName {
    KeyName::new("k")
}

fn field(before: Option<&str>, after: Option<&str>) -> KeyChange {
    KeyChange::SetField {
        name: name(),
        field: b"f".to_vec(),
        before: before.map(Into::into),
        after: after.map(Into::into),
        source: before.and(after).map(|_| "f".into()),
    }
}

/// Gives a field a value from another field, or from the user. A removed field has no new
/// value.
fn changed(
    field: &str,
    before: Option<&str>,
    after: Option<&str>,
    source: Option<&str>,
) -> KeyChange {
    KeyChange::SetField {
        name: name(),
        field: field.into(),
        before: before.map(Into::into),
        after: after.map(Into::into),
        source: source.map(Into::into),
    }
}

/// Returns the changes of one new name, like the edit of a cell.
fn rename(from: &str, to: &str, value: &str) -> [KeyChange; 2] {
    [
        changed(from, Some(value), None, None),
        changed(to, None, Some(value), Some(from)),
    ]
}

fn item(index: u64, before: &str, after: Option<&str>) -> KeyChange {
    KeyChange::SetItem {
        name: name(),
        index,
        before: before.into(),
        after: after.map(Into::into),
    }
}

fn push(item: &str, is_first: bool) -> KeyChange {
    KeyChange::Push {
        name: name(),
        item: item.into(),
        is_first,
    }
}

fn pending(changes: impl IntoIterator<Item = KeyChange>) -> Pending {
    let mut pending = Pending::default();
    changes.into_iter().for_each(|change| pending.add(change));
    pending
}

#[test]
fn a_second_change_keeps_the_value_that_the_user_read() {
    let changes = [field(Some("1"), Some("2")), field(Some("2"), Some("3"))];
    assert_eq!(pending(changes).ordered(), [field(Some("1"), Some("3"))]);
    let changes = [item(4, "a", Some("b")), item(4, "b", None)];
    assert_eq!(pending(changes).ordered(), [item(4, "a", None)]);
}

#[test]
fn the_first_value_removes_the_change() {
    let changes = [field(Some("1"), Some("2")), field(Some("2"), Some("1"))];
    assert!(pending(changes).is_empty());
    let changes = [field(None, Some("2")), field(Some("2"), None)];
    assert!(pending(changes).is_empty());
    let member = |is_member| KeyChange::SetMember {
        name: name(),
        member: b"m".to_vec(),
        is_member,
    };
    assert!(pending([member(false), member(true)]).is_empty());
    assert!(pending([field(Some("1"), Some("1"))]).is_empty());
}

#[test]
fn a_value_remembers_the_name_on_the_server() {
    let mut changes = Pending::default();
    changes.add_all(rename("a", "b", "1"));
    changes.add(changed("b", Some("1"), Some("2"), Some("b")));
    changes.add_all(rename("b", "c", "2"));
    let removal = changed("a", Some("1"), None, None);
    let expected = [changed("c", None, Some("2"), Some("a")), removal.clone()];
    assert_eq!(changes.ordered(), expected);

    // The first name leaves only the new value.
    changes.add_all(rename("c", "a", "2"));
    let expected = [changed("a", Some("1"), Some("2"), Some("a"))];
    assert_eq!(changes.ordered(), expected);

    // The value takes the place of a field that the user removed.
    let mut changes = pending([changed("b", Some("1"), None, None)]);
    changes.add_all(rename("a", "b", "1"));
    let expected = [changed("b", Some("1"), Some("1"), Some("a")), removal];
    assert_eq!(changes.ordered(), expected);

    // The server does not have a new field.
    let mut changes = pending([changed("n", None, Some("1"), None)]);
    changes.add(changed("n", Some("1"), Some("2"), Some("n")));
    changes.add_all(rename("n", "m", "2"));
    assert_eq!(changes.ordered(), [changed("m", None, Some("2"), None)]);
    changes.add(changed("m", Some("2"), None, None));
    assert!(changes.is_empty());
}

#[test]
fn an_added_value_is_not_from_the_field_with_the_same_name() {
    let (old, new) = (Some("1"), Some("9"));
    let value_of_short = changed("new", None, old, Some("short"));
    // The user adds the value with the free name, or gives the name to an added value.
    let mut changes = Pending::default();
    changes.add_all(rename("short", "new", "1"));
    changes.add(changed("short", None, new, None));
    let expected = [changed("short", old, new, None), value_of_short.clone()];
    assert_eq!(changes.ordered(), expected);
    changes.add(changed("short", new, Some("8"), Some("short")));
    assert_eq!(changes.ordered()[0], changed("short", old, Some("8"), None));

    let mut changes = pending([changed("n", None, new, None)]);
    changes.add_all(rename("short", "new", "1"));
    changes.add_all(rename("n", "short", "9"));
    assert_eq!(changes.ordered(), expected);

    // An equal value is also another value.
    let mut changes = Pending::default();
    changes.add_all(rename("short", "new", "1"));
    changes.add(changed("short", None, old, None));
    let expected = [changed("short", old, old, None), value_of_short];
    assert_eq!(changes.ordered(), expected);
    changes.add(changed("short", old, None, None));
    assert_eq!(changes.ordered()[1], changed("short", old, None, None));
}

#[test]
fn a_name_can_belong_to_several_values_in_turn() {
    let (short, long) = (Some("1"), Some("2"));
    let list = |steps: &[[KeyChange; 2]]| {
        let mut changes = Pending::default();
        for step in steps {
            changes.add_all(step.clone());
        }
        changes.ordered()
    };
    // The earlier name is the one on the server, also if another value has the name now.
    assert_eq!(
        list(&[rename("long", "new", "2"), rename("short", "long", "1")]),
        [
            changed("long", long, short, Some("short")),
            changed("new", None, long, Some("long")),
            changed("short", short, None, None),
        ]
    );
    assert_eq!(
        list(&[rename("short", "new", "1"), rename("long", "short", "2")]),
        [
            changed("short", short, long, Some("long")),
            changed("new", None, short, Some("short")),
            changed("long", long, None, None),
        ]
    );
    let exchange = [
        rename("short", "new", "1"),
        rename("long", "short", "2"),
        rename("new", "long", "1"),
    ];
    assert_eq!(
        list(&exchange),
        [
            changed("short", short, long, Some("long")),
            changed("long", long, short, Some("short")),
        ]
    );
    let back = [
        rename("short", "new", "2"),
        rename("long", "short", "1"),
        rename("new", "long", "2"),
    ];
    assert_eq!(list(&[exchange, back].concat()), []);
}

#[test]
fn a_kept_field_has_its_expiry_alone() {
    let mut changes = Pending::default();
    changes.add_all(rename("a", "b", "1"));
    // The user keeps the field with the earlier name too.
    changes.add(changed("a", Some("1"), Some("1"), Some("a")));
    assert_eq!(changes.ordered(), [changed("b", None, Some("1"), None)]);
    assert!(changes.undo());
    let source = changed("b", None, Some("1"), Some("a"));
    assert_eq!(changes.ordered()[0], source);
}

#[test]
fn the_order_keeps_the_positions_and_the_key() {
    let rename = KeyChange::Rename {
        name: name(),
        to: KeyName::new("new"),
    };
    let expiry = KeyChange::SetExpiry {
        name: name(),
        expires_in: Some(Duration::from_secs(5)),
    };
    let changes = [
        rename.clone(),
        expiry.clone(),
        push("first", true),
        item(1, "b", None),
        item(7, "h", None),
        item(3, "d", Some("D")),
        push("last", false),
    ];
    assert_eq!(
        pending(changes).ordered(),
        [
            item(3, "d", Some("D")),
            push("last", false),
            item(7, "h", None),
            item(1, "b", None),
            push("first", true),
            expiry,
            rename,
        ]
    );
}

#[test]
fn a_list_is_never_empty_between_two_changes() {
    let all = [item(0, "a", None), item(1, "b", None)];
    let mut changes = pending([push("x", true), push("y", true)]);
    changes.add_all(all.clone());
    // The server deletes a list without elements, and with it the time of the key.
    let expected = [item(1, "b", None), item(0, "a", Some("x")), push("y", true)];
    assert_eq!(changes.ordered(), expected);
    assert_eq!(changes.len(), expected.len());
    changes.applied(1);
    assert_eq!(changes.ordered(), expected[1..]);

    // The element at the end keeps the list.
    let [first, second] = all;
    let changes = pending([push("x", true), push("z", false), first, second]);
    assert_eq!(
        changes.ordered(),
        [
            push("z", false),
            item(1, "b", None),
            item(0, "a", None),
            push("x", true),
        ]
    );
    // The element at the start stays.
    let changes = [push("x", true), item(1, "b", None)];
    let expected = [item(1, "b", None), push("x", true)];
    assert_eq!(pending(changes).ordered(), expected);
}

#[test]
fn a_new_key_takes_the_later_changes() {
    let create = |items, key: &str, seconds| KeyChange::Create {
        name: KeyName::new(key),
        items,
        expires_in: Some(Duration::from_secs(seconds)),
    };
    let list = |items: &[&str]| {
        KeyItems::List(items.iter().map(|item| item.as_bytes().to_vec()).collect())
    };
    let mut pending = pending([
        create(list(&["a", "b"]), "k", 5),
        push("c", false),
        push("z", true),
        item(1, "a", None),
        item(1, "b", Some("B")),
        KeyChange::SetExpiry {
            name: name(),
            expires_in: Some(Duration::from_secs(9)),
        },
        KeyChange::Rename {
            name: name(),
            to: KeyName::new("n"),
        },
    ]);
    assert_eq!(pending.ordered(), [create(list(&["z", "B", "c"]), "n", 9)]);
    pending.add(KeyChange::Delete {
        name: KeyName::new("n"),
    });
    assert!(pending.is_empty());
}

#[test]
fn a_deletion_replaces_the_other_changes_of_the_key() {
    let delete = KeyChange::Delete { name: name() };
    let changes = [field(Some("1"), Some("2")), delete.clone(), delete.clone()];
    let mut pending = pending(changes);
    assert_eq!(pending.ordered(), [delete]);
    pending.keep(&name());
    assert!(pending.is_empty());
    assert!(pending.undo());
    assert!(pending.is_deleted(&name()));
}

#[test]
fn undo_and_redo_go_through_the_steps() {
    let mut pending = pending([push("a", false), push("b", false)]);
    assert!(pending.undo());
    assert_eq!(pending.ordered(), [push("a", false)]);
    assert!(pending.redo());
    assert_eq!(pending.ordered().len(), 2);
    assert!(!pending.redo());
    pending.discard();
    assert!(pending.is_empty());
    assert!(pending.undo());
    assert_eq!(pending.ordered().len(), 2);
    assert!(pending.undo());
    pending.add(push("c", false));
    assert!(!pending.redo());
}

#[test]
fn the_server_has_the_first_changes() {
    let mut pending = pending([push("z", true), push("a", false), item(0, "x", None)]);
    pending.applied(2);
    assert_eq!(pending.ordered(), [push("z", true)]);
    // An undone step must not send a change again.
    assert!(!pending.undo());
    assert!(!pending.redo());
    pending.applied(5);
    assert!(pending.is_empty());
}

#[test]
fn an_added_element_can_change() {
    let mut pending = pending([push("a", false), push("b", false)]);
    pending.replace_added(1, Some(push("B", false)));
    assert_eq!(pending.ordered(), [push("a", false), push("B", false)]);
    pending.replace_added(0, None);
    assert_eq!(pending.ordered(), [push("B", false)]);
}

#[test]
fn a_new_name_must_be_free() {
    let pending = pending([
        KeyChange::Rename {
            name: name(),
            to: KeyName::new("new"),
        },
        KeyChange::Delete {
            name: KeyName::new("old"),
        },
    ]);
    for used in ["k", "new", "old"] {
        assert!(pending.uses(&KeyName::new(used)), "{used}");
    }
    assert!(!pending.uses(&KeyName::new("other")));
}

#[test]
fn the_time_that_the_key_has_removes_the_change() {
    let mut pending = pending([KeyChange::SetExpiry {
        name: name(),
        expires_in: None,
    }]);
    assert_eq!(pending.expiry(&name()), Some(None));
    pending.keep_expiry(&name());
    assert!(pending.is_empty());
}

#[test]
fn an_entry_of_a_new_stream_can_go_away() {
    let entry = StreamEntry {
        id: String::new(),
        fields: vec![(b"a".to_vec(), b"1".to_vec())],
    };
    let mut pending = pending([KeyChange::Create {
        name: name(),
        items: KeyItems::Stream(vec![entry.clone()]),
        expires_in: None,
    }]);
    pending.add(KeyChange::AddEntry {
        name: name(),
        fields: vec![(b"b".to_vec(), b"2".to_vec())],
    });
    let Some(KeyItems::Stream(entries)) = pending.created(&name()).map(|(items, _)| items) else {
        panic!("the stream is new");
    };
    // The newest entry comes first.
    assert_eq!(entries[0].fields[0].0, b"b");
    pending.remove_created_entry(&name(), 0);
    let Some((KeyItems::Stream(entries), None)) = pending.created(&name()) else {
        panic!("the stream is new");
    };
    assert_eq!(entries, &[entry]);
}

#[test]
fn the_doubt_ends_with_an_answer_or_with_a_new_list() {
    const UNCLEAR: &str = "The database possibly has them already.";
    const ABSENT: &str = "The database does not have them yet.";
    let change = || field(Some("1"), Some("2"));
    let mut pending = pending([change(), push("a", false)]);
    assert_eq!(pending.explain(), ABSENT);
    pending.doubt();
    pending.add(push("b", false));
    assert_eq!(pending.explain(), UNCLEAR);
    pending.applied(1);
    assert_eq!(pending.explain(), ABSENT);

    pending.doubt();
    pending.discard();
    // The same changes return.
    assert!(pending.undo());
    assert_eq!(pending.explain(), UNCLEAR);
    pending.discard();
    pending.add(change());
    assert_eq!(pending.explain(), ABSENT);
    // The changes from before the new list return with their doubt.
    assert!(pending.undo() && pending.undo());
    assert_eq!(pending.explain(), UNCLEAR);
    assert!(pending.redo() && pending.redo());
    assert_eq!(pending.explain(), ABSENT);
}
