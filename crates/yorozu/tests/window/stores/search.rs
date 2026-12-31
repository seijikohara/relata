//! The names of a search engine in the sidebar, and the sample server itself.

use super::*;

/// The position of the connection in the sidebar.
const CONNECTION: usize = FIRST_STORE + 3;
/// More rows than the sidebar of a test has.
const ROWS: usize = 40;

impl Desk<'_> {
    /// Returns the rows below the connection as VoiceOver reads them.
    fn search_rows(&mut self) -> Vec<String> {
        self.sidebar_rows().split_off(CONNECTION + 1)
    }

    fn sidebar_rows(&mut self) -> Vec<String> {
        self.act(|window, _| {
            let rows = (0..ROWS).map_while(|row| window.within("rows").try_find(("row", row)));
            rows.filter_map(|row| row.label().map(ToString::to_string))
                .collect()
        })
    }

    /// Clicks a row below the connection. The first one has the number 0.
    fn click_name(&mut self, row: usize) {
        let row = CONNECTION + 1 + row;
        self.act(|window, cx| window.within("rows").click(("row", row), cx));
    }

    fn opened_place(&mut self) -> Option<Place> {
        self.cx.update(|cx| {
            let documents = self.shell.read(cx).documents()?;
            Some(documents.read(cx).place().clone())
        })
    }
}

#[gpui_kit::test]
fn the_names_have_titles(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_search();
    let expected = [
        "Indexes",
        "Index orders-2026",
        "Index products",
        "Aliases",
        "Alias orders",
        "Data streams",
        "Data stream page-views",
        "System",
    ];
    assert_eq!(desk.search_rows(), expected);
    desk.click_name(4);
    let alias = Place::new(PlaceKind::Alias, ["orders"]);
    assert_eq!(desk.opened_place(), Some(alias));

    // The names of the product are at the end, and only a click shows them.
    desk.click_name(7);
    let rows = desk.search_rows();
    assert_eq!(rows[8..], ["Index .ds-page-views-000001"]);
    // The left arrow goes to the title, and closes it. The right one opens it again.
    desk.press("left");
    assert_eq!(desk.search_rows(), expected);
    desk.press("right");
    assert_eq!(desk.search_rows().len(), expected.len() + 1);
    desk.click_name(0);
    assert_eq!(desk.search_rows()[..2], ["Indexes", "Aliases"]);
}

#[gpui_kit::test]
fn the_filter_finds_the_names_of_the_product(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_search();
    desk.press("alt-cmd-f");
    desk.write("PAGE");
    assert_eq!(
        desk.sidebar_rows(),
        [
            "Shop search, connected",
            "Data streams",
            "Data stream page-views",
            "System",
            "Index .ds-page-views-000001",
        ]
    );
}

#[gpui_kit::test]
fn a_server_without_an_index_has_an_instruction(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = SearchServer::empty();
    desk.show_store(SEARCH, &server);
    let expected = ["No indexes yet. Create one in a console.", "System"];
    assert_eq!(desk.search_rows(), expected);
    assert_eq!(server.send("PUT", "/orders", "").0, 200);
    let connections = desk.connections();
    desk.act(|_, cx| {
        connections.update(cx, |all, cx| all.read_places(SEARCH, None, cx));
    });
    let expected = ["Indexes", "Index orders", "System"];
    assert_eq!(desk.search_rows(), expected);
}

#[gpui_kit::test]
fn the_list_of_all_names_has_no_names_of_the_product(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_search();
    let names = [
        ("orders", None),
        ("orders-2026", Some(2_400)),
        ("page-views", Some(180)),
        ("products", Some(48)),
    ];
    let names = names.map(|(name, count)| (name.to_owned(), count));
    assert_eq!(desk.places(SEARCH), names);
    desk.press("cmd-k");
    desk.write("page-views");
    desk.press("enter");
    let stream = Place::new(PlaceKind::DataStream, ["page-views"]);
    assert_eq!(desk.opened_place(), Some(stream));
}

/// The sample answers as the real server, so the connection reads each answer.
#[test]
fn the_sample_server_answers_the_connection() {
    let store = connect(SEARCH, &SearchServer::new());
    assert_eq!(store.info().product, "OpenSearch");
    let control = Control::default();
    for (kind, name) in [
        (PlaceKind::Index, "orders-2026"),
        (PlaceKind::Alias, "orders"),
        (PlaceKind::DataStream, "page-views"),
    ] {
        let place = Place::new(kind, [name]);
        let structure = store.structure(&place, &control).unwrap();
        assert!(!structure.listings[0].rows.is_empty(), "{name}");
        assert!(structure.definition.is_some(), "{name}");
    }
    let replies = run(&store, "GET /_cat/indices", 100).unwrap();
    let [Reply::Rows { columns, rows }] = replies.as_slice() else {
        panic!("{replies:?}");
    };
    assert_eq!((columns.len(), rows.len()), (10, 2));
}
