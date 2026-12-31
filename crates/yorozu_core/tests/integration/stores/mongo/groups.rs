//! Groups with three servers.

use std::{thread, time::Instant};

use mongodb::bson::{Bson, doc};
use yorozu_core::{
    Control, Data, DataStore, DocumentChange, DocumentPage, DocumentQuery, Error, Mark, Place,
    PlaceKind, Profile,
};

use super::{
    documents::SHORT,
    server::{GROUP, Mongo, Settings, collection, find, open_operations, try_open},
};
use crate::servers::wait_until;

/// The time without an answer before the other servers select a new primary server. The
/// usual time would make the tests longer.
const ELECTION_MILLISECONDS: i32 = 2_000;

/// Starts three servers. The first one is the primary server.
fn start() -> [Mongo; 3] {
    let is_member = true;
    let settings = Settings {
        is_member,
        ..Settings::default()
    };
    let servers = [(); 3].map(|()| Mongo::start_empty(settings));
    let members = servers.iter().enumerate().map(|(index, server)| {
        let id = i32::try_from(index).unwrap();
        let host = format!("localhost:{}", server.port);
        Bson::from(doc! { "_id": id, "host": host, "priority": if id == 0 { 2 } else { 1 } })
    });
    let config = doc! {
        "_id": GROUP,
        "members": members.collect::<Vec<_>>(),
        "settings": { "electionTimeoutMillis": ELECTION_MILLISECONDS },
    };
    servers[0].admin(doc! { "replSetInitiate": config });
    servers[0].wait_for_primary();
    for server in &servers[1..] {
        wait_until(|| is(server, "secondary"));
    }
    servers
}

/// Returns whether a server has a role.
fn is(server: &Mongo, role: &str) -> bool {
    server.admin(doc! { "hello": 1 }).get_bool(role).unwrap()
}

/// Returns a profile for the complete group.
fn all(server: &Mongo, options: &str) -> Profile {
    server.with(|cluster| cluster.options = format!("replicaSet={GROUP}&{options}"))
}

fn page(store: &DataStore, place: &Place, after: Option<&Mark>) -> Result<DocumentPage, Error> {
    let query = DocumentQuery {
        filter: String::new(),
        sort: Vec::new(),
        page_size: 2,
    };
    let documents = store.documents().unwrap();
    documents.page(place, &query, after, &Control::default())
}

fn insert(store: &DataStore, place: &Place, ids: &[i32]) -> Result<usize, Error> {
    let changes = ids.iter().map(|id| {
        let id = Data::integer(*id);
        DocumentChange::Insert(Data::Object(vec![("_id".to_owned(), id)]))
    });
    let changes: Vec<_> = changes.collect();
    let (documents, permit) = (store.documents().unwrap(), store.permit().unwrap());
    let report = documents.apply(place, &changes, permit, &Control::default());
    report.map(|report| report.applied)
}

fn ids(page: &DocumentPage) -> Vec<i64> {
    let ids = page
        .documents
        .iter()
        .map(|document| document.id.as_integer());
    ids.map(Option::unwrap).collect()
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_select_a_new_primary_server() {
    let servers = start();
    let place = collection("shop", "orders");
    // The address of a server that is not the primary one also leads to the group.
    let store = try_open(all(&servers[1], "w=majority")).unwrap();
    assert_eq!(insert(&store, &place, &[1, 2, 3, 4, 5]), Ok(5));
    let first = page(&store, &place, None).unwrap();
    assert_eq!(ids(&first), [1, 2]);

    servers[0].stop();
    let others = &servers[1..];
    wait_until(|| others.iter().any(|server| is(server, "isWritablePrimary")));
    // The cursor of the first server is lost, and the list continues on the new one.
    let second = page(&store, &place, first.next.as_ref()).unwrap();
    assert_eq!(ids(&second), [3, 4]);
    assert_eq!(insert(&store, &place, &[6, 7]), Ok(2));
    let primary = others.iter().find(|server| is(server, "isWritablePrimary"));
    assert_eq!(find(primary.unwrap(), &place, doc! {}).len(), 7);

    // Two of three servers are necessary for a change.
    servers[1].stop();
    // The last server needs a moment to give up its role.
    wait_until(|| !is(&servers[2], "isWritablePrimary"));
    let mut profile = all(&servers[2], "w=majority");
    profile.connect_timeout = SHORT;
    let error = try_open(profile).unwrap_err();
    assert!(matches!(error, Error::Connect { .. }), "{error:?}");
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn of_mongo_accept_changes_only_on_the_primary_server() {
    let servers = start();
    let place = collection("shop", "orders");
    let store = try_open(all(&servers[0], "readPreference=secondary&w=3")).unwrap();
    assert_eq!(insert(&store, &place, &[1, 2]), Ok(2));
    let first = page(&store, &place, None).unwrap();
    assert_eq!(ids(&first), [1, 2]);

    // The server that runs a command is not known, so a cancellation asks all of them.
    let documents = store.documents().unwrap();
    let is_active = || {
        servers[1..]
            .iter()
            .any(|server| open_operations(server, "shop") > 0)
    };
    let control = Control::default();
    let slow = DocumentQuery {
        filter: "{ $where: 'while (true) {}' }".to_owned(),
        sort: Vec::new(),
        page_size: 1,
    };
    thread::scope(|scope| {
        let running = scope.spawn(|| documents.page(&place, &slow, None, &control));
        wait_until(is_active);
        assert_eq!(open_operations(&servers[0], "shop"), 0);
        let start = Instant::now();
        control.cancel();
        assert_eq!(running.join().unwrap(), Err(Error::Canceled));
        assert!(start.elapsed() < SHORT);
        assert!(!is_active());
    });

    // Without the name of the group, the connection leads to exactly one server.
    let store = try_open(servers[1].profile()).unwrap();
    assert_eq!(ids(&page(&store, &place, None).unwrap()), [1, 2]);
    let shop = Place::new(PlaceKind::Database, ["shop"]);
    let places = store.places(Some(&shop), &Control::default());
    assert_eq!(places.unwrap().len(), 1);
    for changes in [&[3][..], &[3, 4]] {
        let error = insert(&store, &place, changes).unwrap_err();
        assert!(
            error.to_string().contains("not the primary server"),
            "{error}"
        );
    }
}
