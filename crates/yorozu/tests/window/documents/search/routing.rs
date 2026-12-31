//! Documents with the same `_id` in several shards. The routing selects the shard.

use super::*;

/// The identifier of both documents.
const TWIN: &str = "twin";
/// The routing of the second document. The first one has none.
const ROUTING: &str = "mina";
const ROUTINGS: [Option<&str>; 2] = [None, Some(ROUTING)];

/// Returns the places with the documents, and the index that contains the documents.
fn places() -> [(Place, &'static str); 2] {
    [(index(PRODUCTS), PRODUCTS), (alias(), ORDERS)]
}

fn path(index: &str, routing: Option<&str>) -> String {
    let parameter = routing.map_or_else(String::new, |routing| format!("?routing={routing}"));
    format!("/{index}/_doc/{TWIN}{parameter}")
}

/// Returns the note of each document on the server.
fn notes(server: &SearchServer, index: &str) -> [Option<String>; 2] {
    ROUTINGS.map(|routing| {
        let (_, answer) = server.send("GET", &path(index, routing), "");
        let note = answer.get("_source")?.get("note")?;
        note.as_text().map(str::to_owned)
    })
}

fn texts(notes: [Option<&str>; 2]) -> [Option<String>; 2] {
    notes.map(|note| note.map(str::to_owned))
}

impl Desk<'_> {
    /// Opens a place with two documents that have the same identifier.
    fn open_twins(&mut self, place: &Place, index: &str) -> SearchServer {
        let server = self.open_search();
        for (routing, note) in ROUTINGS.into_iter().zip(["Plain", "Routed"]) {
            let content = format!(r#"{{"note": "{note}"}}"#);
            assert_eq!(server.send("PUT", &path(index, routing), &content).0, 201);
        }
        self.open_place(SEARCH, place);
        self.apply_text(
            "condition",
            &format!(r#"{{"ids": {{"values": ["{TWIN}"]}}}}"#),
        );
        assert_eq!(self.document_count(), 2);
        server
    }

    fn row_of(&mut self, routing: Option<&str>) -> usize {
        let routing = routing.map(Data::text);
        (0..2)
            .find(|row| self.document_value(*row, "_routing") == routing)
            .unwrap()
    }

    /// Returns the note of each document in the table.
    fn shown_notes(&mut self) -> [Option<String>; 2] {
        ROUTINGS.map(|routing| {
            let row = self.row_of(routing);
            Some(self.text_of(row, "note"))
        })
    }
}

#[gpui_kit::test]
fn a_command_concerns_only_the_document_of_its_row(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for (place, index) in places() {
        let server = desk.open_twins(&place, index);
        let start = texts([Some("Plain"), Some("Routed")]);
        for (position, routing) in ROUTINGS.into_iter().enumerate() {
            let expect = |note: Option<&str>| {
                let mut notes = start.clone();
                notes[position] = note.map(str::to_owned);
                notes
            };
            let row = desk.row_of(routing);
            desk.edit_document(row, "note", "Mine");
            assert_eq!(desk.shown_notes(), expect(Some("Mine")));
            desk.press("cmd-s");
            let title = desk.change_label();
            assert_eq!(
                title.contains("(routing mina)"),
                routing.is_some(),
                "{title}"
            );
            desk.click("apply-changes");
            assert_eq!(notes(&server, index), expect(Some("Mine")));
            assert_eq!(desk.shown_notes(), expect(Some("Mine")));
            desk.click("continue");
            desk.click("apply-changes");
            assert_eq!(notes(&server, index), start);

            let row = desk.row_of(routing);
            desk.select_document(row, "note");
            desk.press("cmd-backspace");
            let pending = desk.pending_documents().unwrap();
            assert!(pending.ends_with(": 1 deleted"), "{pending}");
            desk.press("cmd-s");
            let title = desk.change_label();
            assert_eq!(
                title.contains("(routing mina)"),
                routing.is_some(),
                "{title}"
            );
            desk.click("apply-changes");
            assert_eq!(notes(&server, index), expect(None));
            assert_eq!(desk.document_count(), 1);
            desk.click("continue");
            desk.click("apply-changes");
            assert_eq!(notes(&server, index), start);
        }
    }
}

#[gpui_kit::test]
fn the_selection_stays_on_the_document_with_the_routing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for (place, index) in places() {
        let server = desk.open_twins(&place, index);
        for routing in ROUTINGS {
            let row = desk.row_of(routing);
            desk.select_document(row, "note");
            // The document takes the last position, so the other one is the first one.
            let path = path(index, routing);
            let (_, stored) = server.send("GET", &path, "");
            let content = stored.get("_source").unwrap().to_text();
            assert_eq!(server.send("DELETE", &path, "").0, 200);
            assert_eq!(server.send("PUT", &path, &content).0, 201);
            desk.press("cmd-r");
            let (row, _) = desk.of_grid(Grid::selected_cell).unwrap();
            assert_eq!((row, desk.row_of(routing)), (1, 1));
            // The panel shows the document of the selected row.
            desk.click("copy-document");
            let copied: serde_json::Value = serde_json::from_str(&desk.copied()).unwrap();
            assert_eq!(copied["_routing"].as_str(), routing);
        }
    }
}

#[gpui_kit::test]
fn a_conflict_shows_the_present_value_of_the_document_with_the_routing(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    for (place, index) in places() {
        let server = desk.open_twins(&place, index);
        for routing in ROUTINGS {
            let row = desk.row_of(routing);
            desk.edit_document(row, "note", "Mine");
            let path = path(index, routing);
            assert_eq!(server.send("PUT", &path, r#"{"note": "Theirs"}"#).0, 200);
            let expected = notes(&server, index);
            desk.press("cmd-s");
            desk.click("apply-changes");
            let label = desk.change_label();
            assert!(label.contains("The server has \"Theirs\" now."), "{label}");
            assert_eq!(notes(&server, index), expected);
            desk.click("close-changes");

            // The other document is no replacement for a missing one.
            let (_, stored) = server.send("GET", &path, "");
            let content = stored.get("_source").unwrap().to_text();
            assert_eq!(server.send("DELETE", &path, "").0, 200);
            desk.press("cmd-s");
            desk.click("apply-changes");
            let label = desk.change_label();
            assert!(
                label.contains("The server does not have it any more."),
                "{label}"
            );
            desk.click("close-changes");
            desk.click("discard");
            assert_eq!(server.send("PUT", &path, &content).0, 201);
            desk.press("cmd-r");
        }
    }
}
