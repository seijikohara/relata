//! The commands that the server gets in addition to the visible ones.

use super::*;

impl Desk<'_> {
    /// Returns the sentences below the commands.
    fn notes(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let notes = (0_usize..).map_while(|index| window.try_find(("plan-note", index)));
            notes
                .filter_map(|note| note.label().map(ToString::to_string))
                .collect()
        })
    }
}

fn set_field(name: &str, before: Option<&str>) -> KeyChange {
    KeyChange::SetField {
        name: KeyName::new(name),
        field: "a".into(),
        before: before.map(Into::into),
        after: Some("2".into()),
        source: before.map(|_| "a".into()),
    }
}

#[gpui_kit::test]
fn the_review_names_the_commands_for_the_expiry(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let one = Data::integer(1);
    server.put("j", KeyItems::Json(one.clone()));
    server.put("h", KeyItems::Hash(vec![("a".into(), "1".into())]));
    let json = KeyChange::SetJson {
        name: KeyName::new("j"),
        before: one,
        after: Data::integer(2),
    };
    let changes = vec![json.clone(), set_field("h", Some("1")), json];
    desk.review(SESSIONS, keys(), changes);
    let notes = desk.notes();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert!(notes[0].contains("JSON.GET, and PEXPIREAT"), "{notes:?}");
    assert!(notes[1].contains("HPEXPIREAT"), "{notes:?}");
    // The clipboard gets only the commands.
    let commands = desk.commands();
    assert!(!commands.contains("Yorozu"), "{commands}");
    desk.click("close-changes");

    // A new field has no expiry.
    server.put("n", KeyItems::Hash(vec![("b".into(), "1".into())]));
    desk.review(SESSIONS, keys(), vec![set_field("n", None)]);
    assert_eq!(desk.notes(), [""; 0]);
}
