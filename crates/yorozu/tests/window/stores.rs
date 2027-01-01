//! The databases without SQL and without a server, and their places in the sidebar.

mod cassandra;
mod console;
mod documents;
mod dynamodb;
mod graph;
mod keys;
mod search;

use yorozu::model::{ConnectionId, Connections};
use yorozu_core::{Access, Backend, Command, Console, DataStore, Error, Place, PlaceKind, Reply};

use super::{
    demo::stores::{
        ARCHIVE, ArchiveServer, CATALOG, DocumentServer, GraphServer, KeyServer, RECOMMENDATIONS,
        Request, SEARCH, SESSIONS, Sample, SearchServer, TIMELINE, TimelineServer, connections,
    },
    *,
};

/// The time after which a protected connection rejects changes again.
const PERMISSION: Duration = Duration::from_secs(15 * 60);
/// The position of the first connection without SQL in the sidebar.
const FIRST_STORE: usize = 4;

impl Desk<'_> {
    /// Connects to the MongoDB server of the shop. The result changes its data, and lets its
    /// requests fail.
    pub(super) fn open_catalog(&mut self) -> DocumentServer {
        let server = DocumentServer::new();
        self.show_store(CATALOG, &server);
        server
    }

    /// Connects to a MongoDB server that has only the database of another app.
    pub(super) fn open_new_catalog(&mut self) -> DocumentServer {
        let server = DocumentServer::without_shop();
        self.show_store(CATALOG, &server);
        server
    }

    /// Connects to the Neo4j server of the shop.
    pub(super) fn open_recommendations(&mut self) -> GraphServer {
        let server = GraphServer::new();
        self.show_store(RECOMMENDATIONS, &server);
        server
    }

    /// Connects to the Redis server of the shop.
    pub(super) fn open_sessions(&mut self) -> KeyServer {
        let server = KeyServer::new();
        self.show_store(SESSIONS, &server);
        server
    }

    /// Connects to the OpenSearch server of the shop.
    pub(super) fn open_search(&mut self) -> SearchServer {
        let server = SearchServer::new();
        self.show_store(SEARCH, &server);
        server
    }

    /// Connects to the account of DynamoDB with the orders of the shop.
    pub(super) fn open_archive(&mut self) -> ArchiveServer {
        let server = ArchiveServer::new();
        self.show_store(ARCHIVE, &server);
        server
    }

    /// Connects to the Cassandra server with the orders of the shop.
    pub(super) fn open_timeline(&mut self) -> TimelineServer {
        let server = TimelineServer::new();
        self.show_store(TIMELINE, &server);
        server
    }

    pub(super) fn show_store<T>(&mut self, id: &str, server: &Sample<T>)
    where
        Sample<T>: Backend + 'static,
    {
        let connections = self.connections();
        let backend = Box::new(server.clone());
        self.act(|_, cx| {
            connections.update(cx, |connections, cx| {
                let profile = connections.entry(id).unwrap().saved.profile.clone();
                let store = DataStore::with_backend(profile, backend).unwrap();
                connections.show_store(id, store, cx);
            });
        });
    }

    fn connections(&mut self) -> Entity<Connections> {
        self.cx
            .update(|cx| self.shell.read(cx).connections().clone())
    }

    /// Protects a connection. Call the function before the connection opens.
    pub(super) fn protect(&mut self, id: &str) {
        let connections = self.connections();
        self.act(|_, cx| {
            connections.update(cx, |connections, cx| {
                let mut saved = connections.entry(id).unwrap().saved.clone();
                saved.profile.is_protected = true;
                connections.save(saved, cx).unwrap();
            });
        });
    }

    /// Allows changes like the user who entered the name of the connection.
    pub(super) fn allow_changes(&mut self, id: &str) {
        let connections = self.connections();
        self.act(|_, cx| {
            connections.update(cx, |all, cx| all.allow_changes(id, PERMISSION, cx));
        });
    }

    /// Opens a tab with a part of a database without SQL.
    pub(super) fn open_place(&mut self, id: &str, place: &Place) {
        let id = ConnectionId::from(id.to_owned());
        self.shell(|shell, window, cx| shell.open_place(&id, place, window, cx));
    }

    fn store(&mut self, id: &str) -> Arc<DataStore> {
        let connections = self.connections();
        self.cx
            .update(|cx| connections.read(cx).store(id).unwrap().store.clone())
    }

    /// Returns the names and the counts of the places that the app read.
    fn places(&mut self, id: &str) -> Vec<(String, Option<u64>)> {
        let connections = self.connections();
        self.cx.update(|cx| {
            let open = connections.read(cx).store(id).unwrap();
            let entries = open.contents().into_iter();
            entries
                .map(|entry| (entry.place.name().to_owned(), entry.count))
                .collect()
        })
    }

    /// Returns the rows below a connection as VoiceOver reads them. `connection` is the
    /// position of the connection in the sidebar.
    fn rows_below(&mut self, connection: usize) -> Vec<String> {
        let rows = self.sidebar_rows().into_iter().skip(connection + 1);
        rows.take_while(|row| !row.ends_with("connected")).collect()
    }

    fn opened_place(&mut self) -> Option<Place> {
        self.cx.update(|cx| {
            let documents = self.shell.read(cx).documents()?;
            Some(documents.read(cx).place().clone())
        })
    }

    /// Opens a console with an example, runs the example, and returns its text and the number
    /// of its results.
    fn run_example(&mut self, id: &str, example: usize) -> (String, usize) {
        let console = self.open_console(id, "");
        self.click(("example", example));
        let editor = self.cx.update(|cx| console.read(cx).editor().clone());
        let text = self.cx.update(|cx| editor.read(cx).value().to_string());
        self.press("cmd-enter");
        (text, self.console_results(&console).len())
    }

    fn is_protected(&mut self, id: &str) -> bool {
        let connections = self.connections();
        self.cx
            .update(|cx| connections.read(cx).entry(id).unwrap().is_protected())
    }
}

/// Connects to a server without the window.
fn connect<T>(id: &str, server: &Sample<T>) -> DataStore
where
    Sample<T>: Backend + 'static,
{
    let mut saved = connections().into_iter();
    let saved = saved.find(|saved| saved.id == id).unwrap();
    DataStore::with_backend(saved.profile, Box::new(server.clone())).unwrap()
}

fn number(value: Option<&yorozu_core::Data>) -> i64 {
    value.and_then(yorozu_core::Data::as_integer).unwrap()
}

/// Returns the only command of a text.
fn command(console: &dyn Console, text: &str) -> Command {
    let mut commands = console.plan(text, 0..text.len());
    assert_eq!(commands.len(), 1, "{text}");
    commands.remove(0)
}

/// Runs the only command of a text with the permission of the store.
fn run(store: &DataStore, text: &str, limit: usize) -> Result<Vec<Reply>, Error> {
    let (mut replies, control) = (Vec::new(), Control::default());
    let command = command(store.console(), text);
    let permit = store.permit().ok();
    store
        .console()
        .run(&command, None, limit, permit, &control, &mut |reply| {
            replies.push(reply);
        })?;
    Ok(replies)
}

#[gpui_kit::test]
fn the_sidebar_shows_the_places_with_their_counts(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_catalog();
    let expected = [
        ("customers", Some(320)),
        ("order_totals", None),
        ("orders", Some(2_400)),
        ("page_views", None),
        ("products", Some(48)),
    ];
    let places = desk.places(CATALOG);
    assert_eq!(
        places,
        expected.map(|(name, count)| (name.to_owned(), count))
    );
    desk.click(("row", FIRST_STORE + expected.len()));
    let place = desk.cx.update(|cx| {
        let documents = desk.shell.read(cx).documents().unwrap();
        documents.read(cx).place().clone()
    });
    assert_eq!(
        place,
        Place::new(PlaceKind::Collection, ["shop", "products"])
    );
}

#[gpui_kit::test]
fn a_label_and_a_numbered_database_open_a_tab(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_recommendations();
    desk.open_sessions();
    let names = desk.places(RECOMMENDATIONS);
    let names: Vec<&str> = names.iter().map(|(name, _)| name.as_str()).collect();
    let labels = ["Category", "Customer", "Product"];
    let types = ["BOUGHT", "IN_CATEGORY", "VIEWED"];
    assert_eq!(names, [labels, types].concat());
    assert_eq!(desk.places(SESSIONS)[0], ("0".to_owned(), Some(1_200)));

    desk.open_place(
        RECOMMENDATIONS,
        &Place::new(PlaceKind::Label, ["neo4j", "Customer"]),
    );
    assert!(
        desk.cx
            .update(|cx| desk.shell.read(cx).documents().is_some())
    );
    desk.open_place(SESSIONS, &Place::new(PlaceKind::KeySpace, ["0"]));
    assert!(desk.cx.update(|cx| desk.shell.read(cx).keys().is_some()));
}

#[gpui_kit::test]
fn a_numbered_database_has_a_noun(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sessions();
    // The noun finds the database in the list of all names.
    desk.press("cmd-k");
    desk.write("database 0");
    desk.press("enter");
    assert!(desk.cx.update(|cx| desk.shell.read(cx).keys().is_some()));
    let titles = desk.act(|window, _| {
        let buttons = (0..10_usize).filter_map(|tab| window.try_find(("close-tab", tab)));
        let labels = buttons.filter_map(|button| button.label().map(ToString::to_string));
        labels.collect::<Vec<_>>()
    });
    assert!(
        titles.contains(&"Close Database 0".to_owned()),
        "{titles:?}"
    );
}

#[gpui_kit::test]
fn a_protected_store_accepts_changes_for_a_time(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.protect(CATALOG);
    desk.open_catalog();
    desk.open_place(
        CATALOG,
        &Place::new(PlaceKind::Collection, ["shop", "orders"]),
    );
    assert!(desk.is_protected(CATALOG));
    assert_eq!(desk.store(CATALOG).permit().unwrap_err(), Error::Protected);
    desk.click("protection");
    desk.write("Shop catalog");
    desk.press("enter");
    assert!(!desk.is_protected(CATALOG));
    assert!(desk.store(CATALOG).permit().is_ok());
    desk.cx.executor().advance_clock(PERMISSION + DELAY);
    desk.cx.run_until_parked();
    assert!(desk.is_protected(CATALOG));
    desk.allow_changes(CATALOG);
    assert!(!desk.is_protected(CATALOG));
}

#[gpui_kit::test]
fn the_tabs_close_with_the_store(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    desk.open_sessions();
    desk.open_place(SESSIONS, &Place::new(PlaceKind::KeySpace, ["0"]));
    let store = desk.store(SESSIONS);
    let id = ConnectionId::from(SESSIONS.to_owned());
    desk.shell(|shell, window, cx| shell.disconnect(&id, window, cx));
    let connections = desk.connections();
    desk.cx.update(|cx| {
        assert!(desk.shell.read(cx).keys().is_none());
        assert!(connections.read(cx).store(SESSIONS).is_none());
    });
    drop(store);
}

#[gpui_kit::test]
fn the_window_shows_that_a_store_reads(cx: &mut TestAppContext) {
    let mut desk = Desk::new(cx);
    let server = desk.open_catalog();
    let database = Place::new(PlaceKind::Database, ["shop"]);
    let connections = desk.connections();
    let is_reading = |desk: &mut Desk<'_>| {
        let connections = desk.connections();
        desk.cx.update(|cx| {
            let open = connections.read(cx).store(CATALOG).unwrap();
            let list = open.places(Some(&database)).unwrap();
            (list.is_reading, list.problem.clone())
        })
    };
    let refresh = |desk: &mut Desk<'_>| {
        desk.begin(|_, cx| {
            connections.update(cx, |all, cx| {
                all.read_places(CATALOG, Some(database.clone()), cx);
            });
        });
    };
    refresh(&mut desk);
    assert_eq!(is_reading(&mut desk), (true, None));
    desk.finish();
    assert_eq!(is_reading(&mut desk), (false, None));

    let error = Error::ConnectionLost("The server closed the connection.".to_owned());
    server.fail_next(Request::Places, error.clone());
    refresh(&mut desk);
    desk.finish();
    let problem = is_reading(&mut desk).1.unwrap();
    assert_eq!(problem, error.to_string());
    // Only one request fails.
    refresh(&mut desk);
    desk.finish();
    assert_eq!(is_reading(&mut desk), (false, None));
}

#[gpui_kit::test]
fn a_request_without_an_answer_ends_after_the_cancellation(_: &mut TestAppContext) {
    let server = KeyServer::new();
    server.hang_next(Request::Places);
    let control = Control::default();
    std::thread::scope(|scope| {
        let work = scope.spawn(|| server.places(None, &control));
        std::thread::sleep(Duration::from_millis(30));
        assert!(!work.is_finished());
        control.cancel();
        assert_eq!(work.join().unwrap(), Err(Error::Canceled));
    });
    assert_eq!(server.places(None, &control), Err(Error::Canceled));
    assert!(server.places(None, &Control::default()).is_ok());
}
