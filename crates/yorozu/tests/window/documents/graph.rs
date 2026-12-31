//! The nodes and the relationships of a graph in the tab.

use super::*;

fn customers() -> Place {
    Place::new(PlaceKind::Label, ["neo4j", "Customer"])
}

#[gpui_kit::test]
fn a_node_changes_its_properties(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_recommendations();
    desk.open_place(RECOMMENDATIONS, &customers());
    assert_eq!(desk.document_titles()[..2], ["elementId", "Labels"]);
    assert_eq!(desk.document_count(), 60);
    let id = desk.of_grid(|grid, cx| match &*grid.rows(cx)[0].value {
        Data::Node(node) => node.id.clone(),
        other => panic!("{other:?} is not a node"),
    });
    desk.edit_document(0, "city", "Naha");
    // The labels and the identifier are not properties.
    for title in ["elementId", "Labels"] {
        desk.select_document(0, title);
        desk.press("enter");
        assert!(desk.of_grid(Grid::field_text).is_none());
    }
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert_eq!(server.property(&id, "city"), Some(Data::text("Naha")));

    // Neo4j has no null, so the property disappears.
    desk.select_document(0, "city");
    desk.press("alt-cmd-backspace");
    assert_eq!(desk.document_value(0, "city"), None);
}

#[gpui_kit::test]
fn a_new_relationship_needs_two_nodes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    desk.open_place(RECOMMENDATIONS, &customers());
    let ids = desk.of_grid(|grid, cx| {
        let rows = grid.rows(cx).iter().take(2);
        let ids = rows.map(|row| match &*row.value {
            Data::Node(node) => node.id.clone(),
            other => panic!("{other:?} is not a node"),
        });
        ids.collect::<Vec<_>>()
    });
    let place = Place::new(PlaceKind::RelationshipType, ["neo4j", "BOUGHT"]);
    desk.open_place(RECOMMENDATIONS, &place);
    assert_eq!(desk.document_titles()[..3], ["elementId", "From", "To"]);
    desk.click("add-document");
    desk.click("accept-value");
    assert!(desk.has_element("accept-value"));
    assert!(desk.alert("relationship-problem").is_some());
    desk.click("start-node");
    desk.write(&ids[0]);
    desk.click("end-node");
    desk.write(&ids[1]);
    desk.press("enter");
    assert!(!desk.has_element("accept-value"));
    assert_eq!(
        desk.pending_documents().unwrap(),
        "1 change in BOUGHT: 1 added"
    );
    let ends = desk.of_grid(|grid, cx| match &*grid.rows(cx).last().unwrap().value {
        Data::Relationship(added) => [added.start.clone(), added.end.clone()],
        other => panic!("{other:?} is not a relationship"),
    });
    assert_eq!(ends.to_vec(), ids);
}

#[gpui_kit::test]
fn the_review_shows_no_property_that_the_server_does_not_get(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    desk.open_place(RECOMMENDATIONS, &customers());
    desk.click("add-document");
    desk.press("cmd-a");
    desk.write("{\"name\": \"Aoi\", \"nickname\": null}");
    desk.press("cmd-enter");
    desk.press("cmd-s");
    let label = desk.change_label();
    assert!(label.contains("Aoi"), "{label}");
    assert!(!label.contains("nickname"), "{label}");
    desk.click("close-changes");
    desk.click("discard");

    // The same content of an old node removes the property.
    desk.select_document(0, "city");
    desk.click("edit-document");
    desk.press("cmd-a");
    desk.write("{\"name\": \"Aoi\", \"city\": null, \"nickname\": null}");
    desk.press("cmd-enter");
    desk.press("cmd-s");
    let label = desk.change_label();
    assert!(label.contains("city"), "{label}");
    assert!(!label.contains("null"), "{label}");
    assert!(!label.contains("nickname"), "{label}");
}
