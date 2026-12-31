//! The commands of the user.

use std::{
    thread,
    time::{Duration, Instant},
};

use yorozu_core::{Access, Control, Data, DataStore, Error, KeyKind, KeyName, KeyQuery, Reply};

use super::{
    Product, TestServer, changes::set_text, content, for_both, place, run, try_apply, try_run,
    value,
};
use crate::servers::{free_port, program};

/// The time after which another connection can end a script, in milliseconds.
pub const SCRIPT_LIMIT: &[&str] = &["--lua-time-limit", "100"];

for_both!(
    an_answer_has_a_fitting_form,
    a_transaction_has_one_result,
    a_protected_connection_only_reads,
    a_refused_command_explains_the_reason,
    an_error_does_not_show_a_password,
    a_cancellation_ends_a_waiting_command,
    a_cancellation_ends_a_script,
    a_script_with_a_change_does_not_stop,
    a_large_answer_is_an_error,
    the_suggestions_have_descriptions,
    a_cluster_shows_the_keys_of_one_server,
    a_replica_of_a_cluster_shows_its_keys,
);

/// Waits until a command of another connection waits, or until a script runs.
pub fn wait_until_busy(observer: &DataStore) {
    let start = Instant::now();
    loop {
        match try_run(observer, "INFO clients").as_deref() {
            Ok([Reply::Value(info)]) if info.to_text().contains("blocked_clients:1") => return,
            // The server answers in this way while a script runs.
            Err(Error::Server(error)) if error.code == "BUSY" => return,
            _ => {}
        }
        assert!(start.elapsed() < Duration::from_secs(20), "nothing runs");
        thread::sleep(Duration::from_millis(5));
    }
}

/// Runs a text in another thread, and cancels it as soon as the server performs it.
pub fn cancel(server: &TestServer, store: &DataStore, text: &str) -> Result<Vec<Reply>, Error> {
    let observer = server.open();
    let control = Control::default();
    let command = store.console().plan(text, 0..text.len()).remove(0);
    thread::scope(|scope| {
        let running = scope.spawn(|| {
            let mut replies = Vec::new();
            let result = store.console().run(
                &command,
                None,
                10,
                store.permit().ok(),
                &control,
                &mut |reply| replies.push(reply),
            );
            result.map(|_| replies)
        });
        wait_until_busy(&observer);
        assert!(!running.is_finished(), "{text}");
        control.cancel();
        running.join().unwrap()
    })
}

fn an_answer_has_a_fitting_form(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    assert_eq!(run(&store, "SET a 1"), [Reply::Message("OK".to_owned())]);
    assert_eq!(value(&store, "GET a"), Data::text("1"));
    assert_eq!(value(&store, "INCR a"), Data::integer(2));
    assert_eq!(value(&store, "GET missing"), Data::Null);
    run(&store, "RPUSH list x y z");
    run(&store, "HSET hash f v g w");
    run(&store, "ZADD zset 1 a 2.5 b");
    let table = |text: &str| match run(&store, text).as_slice() {
        [Reply::Rows { columns, rows }] => (columns.to_vec(), rows.clone()),
        other => panic!("{other:?} is no table\n{text}"),
    };
    let (columns, rows) = table("LRANGE list 0 -1");
    assert_eq!(columns, ["#", "Value"]);
    assert_eq!(rows[2], [Data::integer(3), Data::text("z")]);
    let (columns, rows) = table("HGETALL hash");
    assert_eq!(columns, ["Field", "Value"]);
    assert_eq!(rows[1], [Data::text("g"), Data::text("w")]);
    let (columns, rows) = table("ZRANGE zset 0 -1 WITHSCORES");
    assert_eq!(columns, ["Member", "Score"]);
    assert_eq!(rows[1], [Data::text("b"), Data::Number("2.5".to_owned())]);
    let (_, rows) = table("CONFIG GET maxmemory-policy");
    assert_eq!(
        rows[0],
        [Data::text("maxmemory-policy"), Data::text("noeviction")]
    );
    // A list in a list is one value.
    assert!(matches!(value(&store, "SCAN 0"), Data::Array(items) if items.len() == 2));
    run(&store, r#"SET odd "\xff\x00""#);
    assert_eq!(value(&store, "GET odd").type_name(), "Bytes");

    let command = store.console().plan("LRANGE list 0 -1", 0..16).remove(0);
    let mut replies = Vec::new();
    let first = place(0);
    let control = Control::default();
    store
        .console()
        .run(&command, Some(&first), 2, None, &control, &mut |reply| {
            replies.push(reply);
        })
        .unwrap();
    assert!(
        matches!(replies.as_slice(), [Reply::Rows { rows, .. }, Reply::Truncated]
        if rows.len() == 2)
    );

    let error = try_run(&store, "LPUSH a x").unwrap_err();
    assert!(error.to_string().contains("wrong kind of value"), "{error}");
    assert!(matches!(try_run(&store, "GET \"a"), Err(Error::Syntax(_))));

    // Each command can have another database.
    let command = store.console().plan("SET other 1", 0..11).remove(0);
    let permit = store.permit().ok();
    let second = place(3);
    store
        .console()
        .run(&command, Some(&second), 2, permit, &control, &mut |_| {})
        .unwrap();
    assert_eq!(value(&store, "EXISTS other"), Data::integer(0));
    assert_eq!(store.places(None, &control).unwrap()[3].count, Some(1));
}

fn a_transaction_has_one_result(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    let replies = run(
        &store,
        "MULTI\nSET a 1\n# A comment\nINCR a\nLPUSH a x\nEXEC",
    );
    let [Reply::Rows { rows, .. }] = replies.as_slice() else {
        panic!("{replies:?} is no table");
    };
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[1], [Data::text("INCR a"), Data::integer(2)]);
    assert_eq!(rows[2][1].type_name(), "Error");
    let Err(Error::Server(error)) = try_run(&store, "MULTI\nSET a 5\n\n# more\nSET a\nEXEC") else {
        panic!("the transaction has an error");
    };
    assert_eq!(error.line, Some(4));
    assert_eq!(value(&store, "GET a"), Data::text("2"));
    // The connection of the failed transaction has no open transaction.
    run(&store, "MULTI\nSET a 7\nDISCARD");
    assert_eq!(value(&store, "GET a"), Data::text("2"));
}

fn a_protected_connection_only_reads(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SET a 1");
    store.set_allows_changes(false);
    for text in [
        "SET a 2",
        "GETDEL a",
        "GETEX a EX 10",
        "EVAL \"return 1\" 0",
        // The server does not stop a script that changes its settings or its statistics.
        "EVAL_RO \"return redis.call('SLOWLOG', 'RESET')\" 0",
        "FCALL_RO name 0",
        "UNKNOWN",
        "FLUSHALL",
        "CONFIG SET maxmemory 0",
        "CLIENT KILL TYPE normal",
        "ACL LOG RESET",
        "SORT list STORE other",
        "MULTI\nGET a\nDEL a\nEXEC",
        "PUBLISH channel text",
    ] {
        assert_eq!(try_run(&store, text), Err(Error::Protected), "{text}");
    }
    for text in [
        "GET a",
        "PING",
        "INFO",
        "CONFIG GET maxmemory",
        "CLIENT LIST",
        "SLOWLOG GET",
        "MEMORY USAGE a",
        "OBJECT ENCODING a",
        "ACL WHOAMI",
        "MULTI\nGET a\nTTL a\nEXEC",
    ] {
        assert!(try_run(&store, text).is_ok(), "{text}");
    }
    assert_eq!(value(&store, "GET a"), Data::text("1"));

    // The field of the caller does not decide.
    let mut command = store.console().plan("SET a 2", 0..7).remove(0);
    assert_eq!(command.access, Access::Write);
    command.access = Access::Read;
    let control = Control::default();
    let result = store
        .console()
        .run(&command, None, 1, None, &control, &mut |_| {});
    assert_eq!(result, Err(Error::Protected));
}

#[test]
#[ignore = "needs a server, see docs/development.md"]
fn a_protected_connection_only_reads_with_extensions() {
    let folder = program("YOROZU_TEST_REDIS_MODULES");
    let modules = [
        "redisearch.so",
        "rejson.so",
        "redistimeseries.so",
        "redisbloom.so",
    ];
    let modules = modules.map(|name| folder.join(name).to_str().unwrap().to_owned());
    let arguments = modules
        .iter()
        .flat_map(|path| ["--loadmodule", path.as_str()]);
    let server = TestServer::start(Product::Redis, &arguments.collect::<Vec<&str>>());
    let store = server.open();
    for text in [
        "FT.CREATE index SCHEMA name TEXT",
        "JSON.SET doc $ [1]",
        "TS.ADD series 1 2",
        "BF.ADD bloom a",
    ] {
        run(&store, text);
    }
    store.set_allows_changes(false);
    for text in [
        "FT.CONFIG SET TIMEOUT 100",
        "FT.DICTADD words a",
        "FT.DICTDEL words a",
        "FT.DROPINDEX index",
        "JSON.DEL doc",
        "TS.DEL series 0 5",
        "BF.ADD bloom b",
    ] {
        assert_eq!(try_run(&store, text), Err(Error::Protected), "{text}");
    }
    for text in [
        "FT.SEARCH index *",
        "FT.INFO index",
        "FT.CONFIG GET TIMEOUT",
        "JSON.GET doc",
        "JSON.ARRLEN doc $",
        "TS.RANGE series - +",
        "TS.INFO series",
        "BF.EXISTS bloom a",
    ] {
        let result = try_run(&store, text);
        assert!(result.is_ok(), "{text} {result:?}");
    }
}

fn a_refused_command_explains_the_reason(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    for text in [
        "SUBSCRIBE channel",
        "MONITOR",
        "SELECT 1",
        "AUTH pw",
        "HELLO 3",
        "RESET",
        "CLIENT REPLY OFF",
        "SCRIPT DEBUG YES",
        "MULTI\nSELECT 1\nEXEC",
    ] {
        let error = try_run(&store, text).unwrap_err();
        assert!(matches!(error, Error::NotPossible(_)), "{text} {error:?}");
    }
    let text = "FLUSHALL\nGET a\nKEYS *";
    let commands = store.console().plan(text, 0..text.len());
    let dangers = commands.iter().map(|command| command.danger.is_some());
    assert_eq!(dangers.collect::<Vec<bool>>(), [true, false, true]);
}

fn an_error_does_not_show_a_password(product: Product) {
    let server = TestServer::start(product, &["--rename-command", "CONFIG", ""]);
    let store = server.open();
    // The server repeats only the start of a long command.
    let long = "hunter2-".repeat(30);
    for (text, secret) in [
        ("CONFIG SET requirepass hunter2-pw".to_owned(), "hunter2"),
        (format!("CONFIG SET requirepass {long}"), "hunter2"),
        (
            "MULTI\nCONFIG SET requirepass hunter2-pw\nEXEC".to_owned(),
            "hunter2",
        ),
        ("ACL SETUSER user on #hunter2".to_owned(), "hunter2"),
    ] {
        let error = try_run(&store, &text).unwrap_err();
        assert!(matches!(error, Error::Server(_)), "{error:?}");
        assert!(!format!("{error:?}").contains(secret), "{error:?}");
    }
    let replies = run(&store, "MULTI\nACL SETUSER user on #hunter2\nEXEC");
    assert!(!format!("{replies:?}").contains("hunter2"), "{replies:?}");
}

fn a_cancellation_ends_a_waiting_command(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    for text in ["BLPOP queue 0", "XREAD BLOCK 0 STREAMS stream $"] {
        // The commands have no end of their own.
        assert_eq!(cancel(&server, &store, text), Err(Error::Canceled));
        // No waiting command takes the new element.
        run(&store, "RPUSH queue x");
        assert_eq!(value(&store, "LLEN queue"), Data::integer(1));
        run(&store, "DEL queue");
    }
    let other = server.open();
    // Other reads continue during the wait, and the end of the store ends the wait.
    run(&store, "SET a 1");
    let result = thread::scope(|scope| {
        let waiting = scope.spawn(|| try_run(&store, "BLPOP queue 0"));
        wait_until_busy(&other);
        let entry = content(&store, &KeyName::new("a")).unwrap().entry;
        assert_eq!(entry.kind, KeyKind::Text);
        assert!(!waiting.is_finished());
        store.close();
        waiting.join().unwrap()
    });
    assert_eq!(result, Err(Error::Closed));
    run(&other, "RPUSH queue x");
    assert_eq!(value(&other, "LLEN queue"), Data::integer(1));
}

fn a_cancellation_ends_a_script(product: Product) {
    let server = TestServer::start(product, SCRIPT_LIMIT);
    let store = server.open();
    let library = "#!lua name=lib\\nredis.register_function('endless', \
                   function() while true do end end)";
    run(&store, &format!("FUNCTION LOAD \"{library}\""));
    for text in [
        "EVAL \"while true do end\" 0",
        "EVAL_RO \"while true do end\" 0",
        "FCALL endless 0",
    ] {
        let result = cancel(&server, &store, text);
        assert_eq!(result, Err(Error::Canceled), "{text}");
        assert_eq!(value(&store, "PING"), Data::text("PONG"));
    }
}

fn a_script_with_a_change_does_not_stop(product: Product) {
    let server = TestServer::start(product, SCRIPT_LIMIT);
    let store = server.open();
    // The script ends by itself after at most three seconds.
    let text = "EVAL \"redis.call('SET', 'a', 1) \
                local t = redis.call('TIME') \
                while redis.call('TIME')[1] - t[1] < 3 do end\" 0";
    let result = cancel(&server, &store, text);
    let Err(Error::CancelFailed(reason)) = result else {
        panic!("{result:?} is no failure");
    };
    assert!(reason.contains("already changed data"), "{reason}");
}

fn a_large_answer_is_an_error(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    run(&store, "SETRANGE large 40000000 x");
    let error = try_run(&store, "GET large").unwrap_err();
    assert!(error.to_string().contains("larger than 32 MB"), "{error}");
    assert_eq!(value(&store, "STRLEN large"), Data::integer(40_000_001));
    // The first part of the value has the normal size.
    assert!(
        content(&store, &KeyName::new("large"))
            .unwrap()
            .next
            .is_some()
    );
}

fn the_suggestions_have_descriptions(product: Product) {
    let server = TestServer::start(product, &[]);
    let store = server.open();
    let start = Instant::now();
    loop {
        let found = store.console().suggest("HGETAL", 6, None).candidates;
        assert_eq!(found[0].label, "HGETALL");
        if !found[0].detail.is_empty() {
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::sleep(Duration::from_millis(20));
    }
    let found = store.console().suggest("CONFIG se", 9, None).candidates;
    assert!(
        found
            .iter()
            .any(|item| item.label == "SET" && !item.detail.is_empty())
    );
    run(&store, "SET user:1 a");
    content(&store, &KeyName::new("user:1"));
    let found = store.console().suggest("GET us", 6, Some(&place(0)));
    assert_eq!(found.candidates[0].label, "user:1");
}

/// Repeats a command until its result fits, because a cluster needs some time.
fn wait_for(store: &DataStore, text: &str, fits: impl Fn(&[Reply]) -> bool) {
    let start = Instant::now();
    loop {
        let result = try_run(store, text);
        if result.as_deref().is_ok_and(&fits) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(20), "{result:?}");
        thread::sleep(Duration::from_millis(100));
    }
}

fn a_replica_of_a_cluster_shows_its_keys(product: Product) {
    let start = |more: &[&str]| {
        let port = free_port().to_string();
        let mut arguments = vec!["--cluster-enabled", "yes", "--tls-cluster", "yes"];
        arguments.extend(["--cluster-port", &port]);
        arguments.extend(more);
        (TestServer::start(product, &arguments), port)
    };
    let (first, port) = start(&[]);
    // The servers of a cluster check the certificates of each other.
    let file = |name: &str| first.files.text(name);
    let (ca, certificate, key) = (file("ca.pem"), file("server.pem"), file("server.key"));
    let (second, _) = start(&[
        "--tls-ca-cert-file",
        &ca,
        "--tls-cert-file",
        &certificate,
        "--tls-key-file",
        &key,
    ]);
    let (primary, replica) = (first.open(), second.open());
    run(&primary, "CLUSTER ADDSLOTSRANGE 0 16383");
    run(&primary, "CONFIG SET repl-diskless-sync-delay 0");
    let id = value(&primary, "CLUSTER MYID");
    let id = id.as_text().unwrap();
    run(
        &replica,
        &format!("CLUSTER MEET 127.0.0.1 {} {port}", first.tls_port),
    );
    let text = format!("CLUSTER REPLICATE {id}");
    wait_for(&replica, &text, |_| true);
    wait_for(&primary, "SET a 1", |_| true);
    wait_for(&replica, "DBSIZE", |replies| {
        replies == [Reply::Value(Data::integer(1))]
    });

    let store = second.open();
    assert_eq!(value(&store, "GET a"), Data::text("1"));
    let entry = content(&store, &KeyName::new("a")).unwrap().entry;
    assert_eq!(entry.kind, KeyKind::Text);
    let query = KeyQuery {
        pattern: String::new(),
        kind: None,
        page_size: 10,
    };
    let keys = store.keys().unwrap();
    let page = keys.scan(&place(0), &query, None, &Control::default());
    assert_eq!(page.unwrap().entries.len(), 1);
    let change = set_text("a", "1", "2");
    for error in [
        try_apply(&store, &[change]).unwrap_err(),
        try_run(&store, "SET a 2").unwrap_err(),
    ] {
        let expected = format!("Connect to 127.0.0.1:{}", first.port);
        assert!(error.to_string().contains(&expected), "{error}");
    }
}

fn a_cluster_shows_the_keys_of_one_server(product: Product) {
    // The default port for the other servers of the cluster can be higher than 65535.
    let port = free_port().to_string();
    let arguments = [
        "--cluster-enabled",
        "yes",
        "--cluster-port",
        &port,
        "--tls-cluster",
        "yes",
    ];
    let server = TestServer::start(product, &arguments);
    let store = server.open();
    assert!(store.info().product.ends_with("(one server of a cluster)"));
    run(&store, "CLUSTER ADDSLOTSRANGE 0 16383");
    let start = Instant::now();
    while let Err(error) = try_run(&store, "SET a 1") {
        assert!(start.elapsed() < Duration::from_secs(20), "{error}");
        thread::sleep(Duration::from_millis(100));
    }
    let places = store.places(None, &Control::default()).unwrap();
    assert_eq!((places.len(), places[0].count), (1, Some(1)));
    assert!(content(&store, &KeyName::new("a")).is_some());
}
