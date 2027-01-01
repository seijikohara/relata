//! The sheet with the changes of the databases without SQL.

mod notes;

use std::{cell::RefCell, rc::Rc};

use yorozu::ui::changes::{
    self, Current, Description, DocumentChanges, KeyChanges, ReviewEvent, Subject,
};
use yorozu_core::{
    ChangePlan, ChangeReport, Data, DataStore, Document, DocumentChange, DocumentQuery,
    Documents as _, Error, KeyChange, KeyItems, KeyName, Node, Permit, Place, PlaceKind,
};

use super::{
    demo::stores::{CATALOG, DocumentServer, GraphServer, RECOMMENDATIONS, Request, SESSIONS},
    *,
};

/// The distance of one movement in the list of the changes.
const SCROLL_STEP: f32 = 200.;

type Events = Rc<RefCell<Vec<ReviewEvent>>>;

impl Desk<'_> {
    /// Opens the sheet like a tab, and collects the events for the tab.
    fn review<S: Subject>(&mut self, id: &str, subject: S, changes: Vec<S::Change>) -> Events {
        let connections = self
            .cx
            .update(|cx| self.shell.read(cx).connections().clone());
        let events = Events::default();
        let list = events.clone();
        self.act(|window, cx| {
            let store = connections.read(cx).store(id).unwrap().store.clone();
            let request = changes::Request {
                connections,
                id: id.to_owned().into(),
                store,
                subject,
                changes,
            };
            let report = move |event, _: &mut Window, _: &mut App| {
                list.borrow_mut().push(event);
            };
            changes::open(request, report, window, cx);
            assert!(events.borrow().is_empty());
        });
        events
    }

    /// Returns the description of a change on the sheet.
    fn change(&mut self, index: usize) -> Option<String> {
        self.act(|window, _| {
            let row = window.try_find(("change", index))?;
            row.label().map(ToString::to_string)
        })
    }

    /// Moves the list of the changes like a trackpad, with many short distances.
    fn scroll_changes(&mut self, steps: usize) {
        for _ in 0..steps {
            self.act(|window, cx| {
                let distance = gpui_kit::point(gpui_kit::px(0.), gpui_kit::px(-SCROLL_STEP));
                window.scroll("changes", gpui_kit::ScrollDelta::Pixels(distance), cx);
            });
        }
    }

    fn shows(&mut self, id: &'static str) -> bool {
        self.act(|window, _| window.try_find(id).is_some())
    }

    fn commands(&mut self) -> String {
        self.click("copy-commands");
        self.cx.read_from_clipboard().unwrap().text().unwrap()
    }
}

/// Performs only the first changes, and then reports an error.
#[derive(Clone)]
struct Interrupted {
    changes: DocumentChanges,
    applied: usize,
    /// Whether the server also performs a part of the next change.
    has_part: bool,
    refused: Option<usize>,
    is_atomic: bool,
    error: Error,
}

impl Interrupted {
    fn new(applied: usize, error: Error) -> Self {
        Self {
            changes: DocumentChanges(products()),
            applied,
            has_part: false,
            refused: None,
            is_atomic: false,
            error,
        }
    }
}

impl Subject for Interrupted {
    type Change = DocumentChange;

    fn place(&self) -> &Place {
        self.changes.place()
    }

    fn describe(&self, change: &DocumentChange) -> Description {
        self.changes.describe(change)
    }

    fn targets(&self, change: &DocumentChange) -> Vec<String> {
        self.changes.targets(change)
    }

    fn plan(&self, store: &DataStore, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        Ok(ChangePlan {
            is_atomic: self.is_atomic,
            ..self.changes.plan(store, changes)?
        })
    }

    fn apply(
        &self,
        store: &DataStore,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        let end = self.applied + usize::from(self.has_part);
        let first = &changes[..end.min(changes.len())];
        let report = self.changes.apply(store, first, permit, control)?;
        if self.has_part && first.len() == changes.len() {
            // The server reverses the complete changes and the part.
            return Ok(report);
        }
        Ok(ChangeReport {
            applied: report.applied - usize::from(self.has_part),
            failure: Some(self.error.clone()),
            refused: self.refused,
            ..report
        })
    }

    fn current(
        &self,
        store: &DataStore,
        change: &DocumentChange,
        is_refused: bool,
        control: &Control,
    ) -> Result<Option<Current>, Error> {
        self.changes.current(store, change, is_refused, control)
    }
}

/// Returns the events with a result.
fn results(events: &Events) -> Vec<ReviewEvent> {
    let events = events.take().into_iter();
    events
        .filter(|event| !matches!(event, ReviewEvent::Working(_)))
        .collect()
}

fn products() -> Place {
    Place::new(PlaceKind::Collection, ["shop", "products"])
}

fn customers() -> Place {
    Place::new(PlaceKind::Label, ["neo4j", "Customer"])
}

fn keys() -> KeyChanges {
    KeyChanges(Place::new(PlaceKind::KeySpace, ["0"]))
}

fn query() -> DocumentQuery {
    DocumentQuery {
        filter: String::new(),
        sort: Vec::new(),
        page_size: 3,
    }
}

fn read(server: &DocumentServer) -> Vec<Document> {
    let page = server.page(&products(), &query(), None, &Control::default());
    page.unwrap().documents
}

fn read_nodes(server: &GraphServer) -> Vec<Document> {
    let page = server.page(&customers(), &query(), None, &Control::default());
    page.unwrap().documents
}

/// Changes the number of a product.
fn stock(product: &Document, number: i64) -> DocumentChange {
    let mut fields = product.fields().to_vec();
    let field = fields.iter_mut().find(|(name, _)| name == "stock");
    field.unwrap().1 = Data::integer(number);
    DocumentChange::Replace {
        before: product.clone(),
        after: Data::Object(fields),
    }
}

/// Changes the order of the fields of a product. Only a replacement of the complete document gives
/// the result.
fn swap(product: &Document) -> DocumentChange {
    let mut fields = product.fields().to_vec();
    fields.swap(1, 2);
    DocumentChange::Replace {
        before: product.clone(),
        after: Data::Object(fields),
    }
}

/// Refuses all changes, and does not name the change with the conflict.
fn refused_transaction() -> Interrupted {
    Interrupted {
        is_atomic: true,
        ..Interrupted::new(0, Error::Conflict("a document".to_owned()))
    }
}

/// Changes the city of a customer.
fn move_to(customer: &Document, city: &str) -> DocumentChange {
    let Data::Node(node) = &customer.value else {
        panic!("the document is not a node");
    };
    let mut fields = node.properties.clone();
    fields.retain(|(name, _)| name != "city");
    fields.push(("city".to_owned(), Data::text(city)));
    DocumentChange::Replace {
        before: customer.clone(),
        after: Data::Node(Box::new(Node {
            properties: fields,
            ..(**node).clone()
        })),
    }
}

fn numbers(server: &DocumentServer) -> Vec<i64> {
    let stock = |product: &Document| product.value.get("stock")?.as_integer();
    read(server).iter().filter_map(stock).collect()
}

fn set_text(name: &str, before: &str, after: &str) -> KeyChange {
    KeyChange::SetText {
        name: KeyName::new(name),
        before: before.into(),
        after: after.into(),
    }
}

#[gpui_kit::test]
fn the_documents_change_after_the_review_and_go_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    let id = old[0].id.to_text();
    let changes = vec![
        stock(&old[0], 1_001),
        DocumentChange::Insert(Data::parse("{_id: 1, sku: 'new'}").unwrap()),
        DocumentChange::Delete(old[1].clone()),
    ];
    let events = desk.review(CATALOG, DocumentChanges(products()), changes);
    let number = old[0].value.get("stock").unwrap().to_text();
    assert_eq!(
        desk.change(0).unwrap(),
        format!("Update {id}\nstock, before: {number}, after: 1001")
    );
    assert_eq!(
        desk.change(1).unwrap(),
        "Add New document\n_id, after: 1\nsku, after: \"new\""
    );
    let deletion = desk.change(2).unwrap();
    assert!(deletion.starts_with("Delete "), "{deletion}");
    assert!(deletion.contains("\nsku, before: "), "{deletion}");
    // The title contains the identifier.
    assert!(!deletion.contains("_id"), "{deletion}");
    let commands = desk.commands();
    for name in ["updateOne", "insertOne", "deleteOne"] {
        assert!(commands.contains(name), "{commands}");
    }
    assert!(!desk.shows("progress"));
    assert_eq!(numbers(&server)[0].to_string(), number);

    desk.click("apply-changes");
    let list = events.take();
    let [
        ReviewEvent::Working(Some(work)),
        ReviewEvent::Working(None),
        applied,
    ] = &list[..]
    else {
        panic!("{list:?}");
    };
    assert!(
        work.contains("3 changes to products") && work.contains("only some"),
        "{work}"
    );
    assert_eq!(applied, &ReviewEvent::Applied(3));
    assert_eq!(numbers(&server)[0], 1_001);
    assert!(!desk.shows("apply-changes"));

    desk.click("continue");
    assert_eq!(numbers(&server)[0], 1_001);
    desk.scroll_changes(5);
    assert!(desk.change(2).is_some());
    assert!(!desk.shows("discard-changes"));
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Reverted]);
    let count = server.count(&products(), "", &Control::default());
    assert_eq!(count, Ok(48));
    assert_eq!(numbers(&server)[0].to_string(), number);
}

#[gpui_kit::test]
fn the_remaining_changes_stay_after_a_failure(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    server.change(&products(), &old[1].id, "stock", Data::integer(77));
    // The other user also changed a field that the user did not change.
    server.change(&products(), &old[1].id, "sku", Data::text("other"));
    let changes = (1..).zip(&old);
    let changes = changes.map(|(number, product)| stock(product, number));
    let events = desk.review(CATALOG, DocumentChanges(products()), changes.collect());
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Applied(1)]);
    let progress = desk.act(|window, _| window.find("progress").label().unwrap().to_string());
    assert!(progress.contains("applied 1 of 3 changes"), "{progress}");
    let conflict = desk.change(0).unwrap();
    assert!(
        conflict.contains("after: 2. The server has 77 now."),
        "{conflict}"
    );
    assert!(!conflict.contains("other"), "{conflict}");
    let next = desk.change(1).unwrap();
    assert!(!next.contains("now"), "{next}");
    assert_eq!(desk.change(2), None);
    assert_eq!(desk.commands().matches("updateOne").count(), 2);

    // The next attempt does not send the first change again.
    server.change(
        &products(),
        &old[1].id,
        "stock",
        old[1].value.get("stock").unwrap().clone(),
    );
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Applied(2)]);
    assert_eq!(numbers(&server), [1, 2, 3]);
    // The notice covers both attempts.
    desk.click("continue");
    assert!(desk.change(2).is_some());
    desk.click("apply-changes");
    let old: Vec<i64> = old
        .iter()
        .map(|product| product.value.get("stock").unwrap().as_integer().unwrap())
        .collect();
    assert_eq!(numbers(&server), old);
}

#[gpui_kit::test]
fn a_change_of_the_order_conflicts_with_every_field(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server).remove(0);
    server.change(&products(), &old.id, "stock", Data::integer(77));
    desk.review(CATALOG, DocumentChanges(products()), vec![swap(&old)]);
    let order = desk.change(0).unwrap();
    assert!(
        order.contains("Order of the fields, before: _id, "),
        "{order}"
    );
    desk.click("apply-changes");
    let conflict = desk.change(0).unwrap();
    assert!(
        conflict.ends_with("\nstock. The server has 77 now."),
        "{conflict}"
    );
}

#[gpui_kit::test]
fn a_transaction_without_the_refused_position_marks_the_conflict(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    // The server accepts the first change, because another user changed another field.
    server.change(&products(), &old[0].id, "sku", Data::text("other"));
    server.change(&products(), &old[1].id, "stock", Data::integer(77));
    let changes = vec![stock(&old[0], 1), stock(&old[1], 2)];
    desk.review(CATALOG, refused_transaction(), changes);
    desk.click("apply-changes");
    let accepted = desk.change(0).unwrap();
    assert!(!accepted.contains("now."), "{accepted}");
    let conflict = desk.change(1).unwrap();
    assert!(
        conflict.contains("after: 2. The server has 77 now."),
        "{conflict}"
    );
}

#[gpui_kit::test]
fn a_change_of_the_order_in_a_transaction_shows_the_conflict(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    // The server accepts the first change, because another user changed another field.
    server.change(&products(), &old[0].id, "sku", Data::text("other"));
    server.change(&products(), &old[1].id, "stock", Data::integer(77));
    let changes = vec![stock(&old[0], 1), swap(&old[1])];
    desk.review(CATALOG, refused_transaction(), changes);
    desk.click("apply-changes");
    let accepted = desk.change(0).unwrap();
    assert!(!accepted.contains("now."), "{accepted}");
    let conflict = desk.change(1).unwrap();
    assert!(
        conflict.ends_with("\nstock. The server has 77 now."),
        "{conflict}"
    );
}

#[gpui_kit::test]
fn a_part_of_the_changes_goes_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    let changes = vec![stock(&old[0], 1), stock(&old[1], 2)];
    server.delete(&products(), &old[1].id);
    let events = desk.review(CATALOG, DocumentChanges(products()), changes.clone());
    desk.click("apply-changes");
    let conflict = desk.change(0).unwrap();
    assert!(
        conflict.ends_with("The server does not have it any more."),
        "{conflict}"
    );
    desk.click("undo-changes");
    assert_eq!(numbers(&server)[0], 1);
    assert!(!desk.shows("undo-changes"));
    assert!(!desk.shows("continue"));
    desk.click("apply-changes");
    assert_eq!(
        results(&events),
        [ReviewEvent::Applied(1), ReviewEvent::Reverted]
    );
    assert_eq!(read(&server)[0], old[0]);

    // The Escape key closes the sheet, and the notice offers to undo the part.
    desk.review(CATALOG, DocumentChanges(products()), changes);
    desk.click("apply-changes");
    desk.press("escape");
    assert!(!desk.shows("apply-changes"));
    desk.click("continue");
    desk.click("apply-changes");
    assert_eq!(read(&server)[0], old[0]);
}

#[gpui_kit::test]
fn a_conflict_in_a_graph_names_every_changed_node(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_recommendations();
    let old = read_nodes(&server);
    let id = |index: usize| old[index].id.as_text().unwrap();
    server.change(id(1), "city", Data::text("Nara"));
    server.delete(id(2));
    let changes = old.iter().map(|customer| move_to(customer, "Osaka"));
    let events = desk.review(
        RECOMMENDATIONS,
        DocumentChanges(customers()),
        changes.collect(),
    );
    let title = desk.change(0).unwrap();
    assert!(title.starts_with("Update (:Customer {"), "{title}");
    desk.click("apply-changes");
    assert_eq!(results(&events), []);
    assert!(!desk.shows("progress"));
    assert!(!desk.change(0).unwrap().contains("now"));
    let conflict = desk.change(1).unwrap();
    assert!(
        conflict.contains("The server has \"Nara\" now."),
        "{conflict}"
    );
    let missing = desk.change(2).unwrap();
    assert!(missing.contains("does not have it any more"), "{missing}");
}

#[gpui_kit::test]
fn the_keys_change_together_and_go_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"1".into()));
    server.put("b", KeyItems::Text(b"2".into()));
    let changes = vec![
        set_text("a", "1", "one"),
        KeyChange::Delete {
            name: KeyName::new("b"),
        },
    ];
    let events = desk.review(SESSIONS, keys(), changes);
    assert_eq!(
        desk.change(0).unwrap(),
        "Update a\nValue, before: 1, after: one"
    );
    assert_eq!(desk.change(1).unwrap(), "Delete b");
    assert!(desk.commands().starts_with("MULTI\n"));
    desk.press("enter");
    assert_eq!(results(&events), [ReviewEvent::Applied(2)]);
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"one".into())));
    assert_eq!(server.items("b"), None);
    desk.click("continue");
    desk.press("enter");
    assert_eq!(results(&events), [ReviewEvent::Reverted]);
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"1".into())));
    assert_eq!(server.items("b"), Some(KeyItems::Text(b"2".into())));
}

#[gpui_kit::test]
fn a_conflict_of_a_key_shows_the_present_value(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"1".into()));
    server.put("h", KeyItems::Hash(vec![(b"f".into(), b"new".into())]));
    let field = KeyChange::SetField {
        name: KeyName::new("h"),
        field: b"f".into(),
        before: Some(b"old".into()),
        after: None,
        renamed_from: None,
    };
    // The second change of the key expects the result of the first one.
    let changes = vec![set_text("a", "1", "2"), set_text("a", "2", "3"), field];
    let events = desk.review(SESSIONS, keys(), changes);
    desk.click("apply-changes");
    assert_eq!(results(&events), []);
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"1".into())));
    for index in 0..2 {
        assert!(!desk.change(index).unwrap().contains("now"));
    }
    let conflict = desk.change(2).unwrap();
    assert_eq!(
        conflict,
        "Update h\nf, before: old. The server has new now."
    );
}

#[gpui_kit::test]
fn a_failed_request_is_not_a_missing_value(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"2".into()));
    let lost = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Read, lost);
    let events = desk.review(SESSIONS, keys(), vec![set_text("a", "1", "3")]);
    desk.click("apply-changes");
    let conflict = desk.change(0).unwrap();
    assert!(conflict.contains("could not read"), "{conflict}");
    assert!(!conflict.contains("does not have"), "{conflict}");
    assert_eq!(results(&events), []);
}

#[gpui_kit::test]
fn a_protected_store_needs_the_permission_first(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(SESSIONS);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"1".into()));
    let events = desk.review(SESSIONS, keys(), vec![set_text("a", "1", "2")]);
    assert!(!desk.shows("apply-changes"));
    desk.click("allow-changes");
    desk.write("Sessions");
    desk.press("enter");
    assert_eq!(results(&events), []);
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Applied(1)]);
}

#[gpui_kit::test]
fn the_user_can_close_or_discard(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"1".into()));
    let changes = || vec![set_text("a", "1", "2")];
    let events = desk.review(SESSIONS, keys(), changes());
    desk.click("close-changes");
    assert!(!desk.shows("apply-changes"));
    let events = [events, desk.review(SESSIONS, keys(), changes())];
    desk.press("escape");
    assert!(events.iter().all(|events| events.borrow().is_empty()));
    assert!(!desk.shows("continue"));

    let events = desk.review(SESSIONS, keys(), changes());
    desk.click("discard-changes");
    desk.click("cancel");
    assert_eq!(*events.borrow(), []);
    assert!(desk.shows("apply-changes"));
    desk.click("discard-changes");
    desk.click("perform");
    assert_eq!(*events.borrow(), [ReviewEvent::Discarded]);
    assert!(!desk.shows("apply-changes"));
    assert!(!desk.shows("perform"));
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"1".into())));
}

#[gpui_kit::test]
fn the_sheet_stays_open_while_the_server_works(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"1".into()));
    let events = desk.review(SESSIONS, keys(), vec![set_text("a", "1", "2")]);
    desk.begin(|window, cx| window.click("apply-changes", cx));
    let is_working = matches!(events.borrow()[..], [ReviewEvent::Working(Some(_))]);
    assert!(is_working);
    let work = format!("{:?}", events.borrow());
    assert!(work.contains("1 change to database 0."), "{work}");
    desk.begin(|window, cx| window.press("escape", cx));
    let has_stop = desk.begin(|window, _| window.try_find("stop-changes").is_some());
    assert!(has_stop);
    desk.finish();
    assert_eq!(results(&events), [ReviewEvent::Applied(1)]);
}

#[gpui_kit::test]
fn changes_that_yorozu_cannot_undo_have_no_offer(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let items = ["1", "2", "3"].map(|item| item.into()).to_vec();
    server.put("l", KeyItems::List(items));
    server.put("a", KeyItems::Text(b"1".into()));
    desk.review(SESSIONS, keys(), vec![set_text("a", "1", "2")]);
    desk.click("apply-changes");
    assert!(desk.shows("continue"));
    let removal = KeyChange::SetItem {
        name: KeyName::new("l"),
        index: 1,
        before: b"2".into(),
        after: None,
    };
    let events = desk.review(SESSIONS, keys(), vec![removal]);
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Applied(1)]);
    // The earlier offer does not stay either.
    assert!(!desk.shows("continue"));
}

#[gpui_kit::test]
fn a_place_that_refuses_the_changes_opens_no_sheet(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let view = Place::new(PlaceKind::View, ["shop", "order_totals"]);
    let insert = DocumentChange::Insert(Data::Object(Vec::new()));
    let events = desk.review(CATALOG, DocumentChanges(view), vec![insert]);
    assert!(!desk.shows("apply-changes"));
    let events = [
        events,
        desk.review(CATALOG, DocumentChanges(products()), Vec::new()),
    ];
    assert!(!desk.shows("apply-changes"));
    assert!(events.iter().all(|events| events.borrow().is_empty()));
}

#[gpui_kit::test]
fn a_warning_after_all_changes_is_not_a_failure(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let before = numbers(&server);
    let products = read(&server);
    let error = Error::ConnectionLost("Only one server has the changes.".to_owned());
    let subject = Interrupted {
        is_atomic: true,
        ..Interrupted::new(2, error)
    };
    let changes = vec![stock(&products[0], 900), stock(&products[1], 901)];
    let events = desk.review(CATALOG, subject, changes);
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Applied(2)]);
    assert_eq!(numbers(&server)[..2], [900, 901]);
    assert!(!desk.shows("close-changes"));
    // The user can still undo the changes.
    desk.click("continue");
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Reverted]);
    assert_eq!(numbers(&server), before);
}

#[gpui_kit::test]
fn incomplete_changes_do_not_reach_the_server_again(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let mut attempt = |applied, is_atomic| {
        let products = read(&server);
        let error = Error::Incomplete("The server did not answer.".to_owned());
        let subject = Interrupted {
            is_atomic,
            ..Interrupted::new(applied, error)
        };
        let number = |position: usize| numbers(&server)[position] + 1;
        let changes = (0..3).map(|index| stock(&products[index], number(index)));
        let events = desk.review(CATALOG, subject, changes.collect());
        desk.click("apply-changes");
        for id in ["apply-changes", "discard-changes", "allow-changes"] {
            assert!(!desk.shows(id), "{id}");
        }
        assert_eq!(desk.shows("progress"), applied > 0);
        let results = results(&events);
        desk.click("close-changes");
        assert_eq!(desk.shows("continue"), applied > 0);
        (results, events)
    };
    assert_eq!(attempt(0, true).0, [ReviewEvent::Incomplete(3)]);
    let (result, events) = attempt(1, false);
    assert_eq!(result, [ReviewEvent::Incomplete(2)]);
    // The reversal of the first change is incomplete too.
    desk.click("continue");
    server.fail_next(
        Request::Apply,
        Error::Incomplete("The server did not answer.".to_owned()),
    );
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Reverted]);
    assert!(!desk.shows("apply-changes"));
    assert!(desk.shows("close-changes"));
}

#[gpui_kit::test]
fn a_part_of_the_first_change_goes_back(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let before = numbers(&server);
    let old = read(&server);
    for (applied, progress, title) in [
        (
            0,
            "The server applied only a part of the first change.",
            "Applied a part of a change",
        ),
        (
            1,
            "The server applied 1 of 3 changes and a part of the next one. The sheet shows the \
             remaining 2 changes.",
            "Applied 1 change and a part of another one",
        ),
    ] {
        let error = Error::Incomplete("The second statement failed.".to_owned());
        let subject = Interrupted {
            has_part: true,
            ..Interrupted::new(applied, error)
        };
        let changes = || (0..3).map(|index| stock(&old[index], 900)).collect();
        let events = desk.review(CATALOG, subject.clone(), changes());
        desk.click("apply-changes");
        // The tab forgets the change that the server has in part.
        assert_eq!(results(&events), [ReviewEvent::Incomplete(applied + 1)]);
        let shown = desk.act(|window, _| window.find("progress").label().unwrap().to_string());
        assert_eq!(shown, progress);
        desk.click("undo-changes");
        desk.click("apply-changes");
        assert_eq!(results(&events), [ReviewEvent::Reverted]);
        assert_eq!(numbers(&server), before);

        // The notice also offers to undo the part.
        desk.review(CATALOG, subject, changes());
        desk.click("apply-changes");
        desk.click("close-changes");
        desk.expect_spoken(&[title]);
        desk.click("continue");
        desk.click("apply-changes");
        assert_eq!(numbers(&server), before);
    }
}

#[gpui_kit::test]
fn a_request_with_many_changes_names_the_refused_one(cx: &mut TestAppContext) {
    const NOW: &str = "The server has 77 now.";
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    // Another user changes the second and the third product.
    for product in &old[1..] {
        server.change(&products(), &product.id, "stock", Data::integer(77));
    }
    for (applied, refused, marked) in [
        (0, Some(2), vec![false, false, true]),
        (0, None, vec![false, true, true]),
        // The list does not show the first change any more.
        (1, Some(2), vec![false, true]),
    ] {
        let subject = Interrupted {
            refused,
            ..Interrupted::new(applied, Error::Conflict("the product".to_owned()))
        };
        let changes = old.iter().map(|product| stock(product, 900)).collect();
        desk.review(CATALOG, subject, changes);
        desk.click("apply-changes");
        let rows = (0..3).map_while(|index| desk.change(index));
        let rows: Vec<bool> = rows.map(|row| row.contains(NOW)).collect();
        assert_eq!(rows, marked, "{applied} {refused:?}");
        desk.click("close-changes");
    }
}

#[gpui_kit::test]
fn the_list_explains_a_failure_without_a_conflict(cx: &mut TestAppContext) {
    const REFUSED: &str = "The server refused the change.";
    const STOPPED: &str = "The server stopped during the change.";
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let old = read(&server);
    let failures = [
        (Some(1), Error::NotPossible("No.".to_owned()), Some(REFUSED)),
        (Some(1), Error::Incomplete("No.".to_owned()), Some(STOPPED)),
        (None, Error::NotPossible("No.".to_owned()), None),
        // The server did not receive the change.
        (
            Some(1),
            Error::Connect {
                address: "localhost".to_owned(),
                reason: "No.".to_owned(),
            },
            None,
        ),
    ];
    for (refused, error, explanation) in failures {
        let subject = Interrupted {
            refused,
            ..Interrupted::new(0, error)
        };
        let changes = old.iter().map(|product| stock(product, 900)).collect();
        desk.review(CATALOG, subject, changes);
        desk.click("apply-changes");
        for index in 0..3 {
            let row = desk.change(index).unwrap();
            let found = [REFUSED, STOPPED]
                .into_iter()
                .find(|text| row.ends_with(text));
            let expected = explanation.filter(|_| index == 1);
            assert_eq!(found, expected, "{index} {row}");
        }
        desk.click("close-changes");
    }
    // The server received no change before a rejected sign-in.
    for (error, explains) in [
        (Error::NotPossible("No.".to_owned()), true),
        (Error::Authentication("No.".to_owned()), false),
    ] {
        server.fail_next(Request::Apply, error);
        let subject = Interrupted::new(3, Error::Canceled);
        let changes = old.iter().map(|product| stock(product, 900)).collect();
        desk.review(CATALOG, subject, changes);
        desk.click("apply-changes");
        let row = desk.change(0).unwrap();
        assert_eq!(row.ends_with(REFUSED), explains, "{row}");
        desk.click("close-changes");
    }
}

/// The failures after which the server possibly has the changes.
fn unclear_ends() -> [Error; 4] {
    [
        Error::Unclear("The server did not answer.".to_owned()),
        Error::CommitUnknown,
        Error::ConnectionLost("The server closed the connection.".to_owned()),
        Error::CancelFailed("The server did not answer.".to_owned()),
    ]
}

#[gpui_kit::test]
fn an_unclear_end_asks_for_a_check(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let product = read(&server).remove(0);
    for error in unclear_ends() {
        server.fail_next(Request::Apply, error);
        let changes = vec![stock(&product, 1_001)];
        let events = desk.review(CATALOG, DocumentChanges(products()), changes);
        assert!(desk.alert("unclear-end").is_none());
        desk.click("apply-changes");
        // The tab keeps the change, and reads the content again.
        assert_eq!(results(&events), [ReviewEvent::Applied(0)]);
        let text = desk.alert("unclear-end").unwrap();
        assert!(text.contains("possibly has the changes"), "{text}");
        // The user checks the data before the next attempt.
        assert!(!desk.shows("apply-changes"));
        assert!(desk.change(0).is_some());
        desk.press("enter");
        assert!(!desk.shows("discard-changes"));
        assert_eq!(results(&events), []);
    }
    // A refusal is clear.
    server.fail_next(Request::Apply, Error::NotPossible("No.".to_owned()));
    let changes = vec![stock(&product, 1_001)];
    let events = desk.review(CATALOG, DocumentChanges(products()), changes);
    desk.click("apply-changes");
    assert!(desk.alert("unclear-end").is_none());
    assert_eq!(results(&events), []);
    desk.click("apply-changes");
    assert_eq!(results(&events), [ReviewEvent::Applied(1)]);
}

#[gpui_kit::test]
fn the_user_can_discard_unclear_changes(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    server.put("a", KeyItems::Text(b"1".into()));
    for error in unclear_ends() {
        server.fail_next(Request::Apply, error);
        let events = desk.review(SESSIONS, keys(), vec![set_text("a", "1", "2")]);
        desk.click("apply-changes");
        assert!(desk.alert("unclear-end").is_some());
        assert!(!desk.shows("apply-changes"));
        desk.click("discard-changes");
        desk.click("perform");
        assert_eq!(
            results(&events),
            [ReviewEvent::Applied(0), ReviewEvent::Discarded]
        );
    }
}

#[gpui_kit::test]
fn the_keys_stay_in_the_list_after_an_unclear_end(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_sessions();
    let hash = |fields: &[(&str, &str)]| {
        let fields = fields.iter();
        KeyItems::Hash(fields.map(|(f, v)| ((*f).into(), (*v).into())).collect())
    };
    server.put("only:one", hash(&[("a", "1")]));
    desk.open_place(SESSIONS, &Place::new(PlaceKind::KeySpace, ["0"]));
    desk.press("cmd-f");
    desk.write("only:one");
    desk.press("enter");
    while desk.shows("more-keys") {
        desk.click("more-keys");
    }
    desk.click(("key", 0_usize));
    let tab = desk.cx.update(|cx| desk.shell.read(cx).keys().cloned());
    let tab = tab.expect("the tab shows keys");
    let grid = desk.cx.update(|cx| tab.read(cx).grid().clone());
    desk.act(|window, cx| {
        grid.update(cx, |grid, cx| grid.select(0, 1, cx));
        gpui_kit::Focusable::focus_handle(&grid, cx).focus(window, cx);
    });
    for key in ["enter", "cmd-a"] {
        desk.press(key);
    }
    desk.write("2");
    desk.press("enter");
    let commands = desk.cx.update(|cx| tab.read(cx).commands());
    assert_eq!(commands.len(), 3, "{commands:?}");

    server.put("only:one", hash(&[("a", "1"), ("b", "1")]));
    let lost = Error::CancelFailed("The server did not answer.".to_owned());
    server.fail_next(Request::Apply, lost);
    desk.press("cmd-s");
    desk.click("apply-changes");
    assert!(desk.alert("unclear-end").is_some());
    assert!(!desk.shows("apply-changes"));
    desk.click("close-changes");
    assert_eq!(desk.cx.update(|cx| tab.read(cx).commands()), commands);
    // The tab shows the present fields of the server.
    let rows = desk.cx.update(|cx| grid.read(cx).rows(cx).len());
    assert_eq!(rows, 2);
}

#[gpui_kit::test]
fn an_unclear_reversal_stays_possible(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let before = numbers(&server);
    let product = read(&server).remove(0);
    let changes = vec![stock(&product, 1_001)];
    let events = desk.review(CATALOG, DocumentChanges(products()), changes);
    desk.click("apply-changes");
    desk.click("continue");
    server.fail_next(Request::Apply, Error::CommitUnknown);
    desk.click("apply-changes");
    assert_eq!(
        results(&events),
        [ReviewEvent::Applied(1), ReviewEvent::Reverted]
    );
    assert!(desk.alert("unclear-end").is_some());
    // Only the sheet has the changes that restore the earlier content.
    desk.click("apply-changes");
    assert_eq!(numbers(&server), before);
}

#[gpui_kit::test]
fn only_the_visible_changes_have_elements(cx: &mut TestAppContext) {
    const COUNT: usize = 300;
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let insert = |number: usize| {
        let id = ("_id".to_owned(), Data::text(format!("new {number}")));
        let fields = (1..50).map(|field| (format!("field {field}"), Data::integer(field)));
        DocumentChange::Insert(Data::Object([id].into_iter().chain(fields).collect()))
    };
    let changes = (0..COUNT).map(insert).collect();
    desk.review(CATALOG, DocumentChanges(products()), changes);
    let shown = |desk: &mut Desk<'_>| {
        desk.act(|window, _| {
            let mut shown = Vec::new();
            for index in 0..COUNT {
                if window.try_find(("change", index)).is_some() {
                    shown.push(index);
                }
            }
            shown
        })
    };
    // Each change is higher than the list.
    let first = shown(&mut desk);
    assert!(first.contains(&0) && first.len() <= 3, "{first:?}");
    desk.scroll_changes(20);
    let later = shown(&mut desk);
    assert!(!later.contains(&0) && !later.is_empty(), "{later:?}");
    assert!(later.len() <= 4, "{later:?}");
}
