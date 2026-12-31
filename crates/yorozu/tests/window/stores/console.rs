//! The commands of the three servers in the memory.

use yorozu_core::{Data, KeyItems};

use super::*;

const SOLD: &str = "MATCH p = (c:Customer {name: \"Mina Sato\"})-[:BOUGHT]->(:Product)\
                    -[:IN_CATEGORY]->(:Category) RETURN p";

type Texts<'a> = &'a [&'a str];

fn texts(console: &dyn Console, text: &str, cursor: usize) -> Vec<String> {
    let commands = console.plan(text, cursor..cursor).into_iter();
    commands.map(|command| command.text).collect()
}

fn rows(replies: &[Reply]) -> (&[String], &[Vec<Data>]) {
    match replies.first() {
        Some(Reply::Rows { columns, rows }) => (columns, rows),
        other => panic!("{other:?} is not a table"),
    }
}

#[test]
fn a_position_selects_a_command() {
    let server = DocumentServer::new();
    let text = "// a; b\ndb.orders.find({ note: \"a; b\" });\n\ndb.products.find()\ndb.a.find()";
    assert_eq!(
        texts(&server, text, 20),
        [r#"db.orders.find({ note: "a; b" })"#]
    );
    let position = text.find("products").unwrap();
    assert_eq!(texts(&server, text, position), ["db.products.find()"]);
    assert_eq!(server.plan(text, 0..text.len()).len(), 3);
    let commands = server.plan(text, position - 3..text.len());
    assert_eq!(&text[commands[1].range.clone()], "db.a.find()");

    let server = KeyServer::new();
    let text = "# comment\nGET a\n\nGET b";
    assert_eq!(texts(&server, text, 12), ["GET a"]);
    assert!(texts(&server, text, 3).is_empty());
    let server = GraphServer::new();
    let text = "MATCH (n) RETURN n; MATCH (m) RETURN m";
    assert_eq!(texts(&server, text, 3), ["MATCH (n) RETURN n"]);
}

#[test]
fn a_command_tells_what_it_changes() {
    let (catalog, graph, keys) = (DocumentServer::new(), GraphServer::new(), KeyServer::new());
    let consoles: [(&dyn Console, Texts<'_>, Texts<'_>, Texts<'_>); 3] = [
        (
            &catalog,
            &["db.orders.find()", "db.orders.aggregate([])"],
            &["db.orders.insertOne({})", "db.orders.deleteMany({ a: 1 })"],
            &[
                "db.orders.deleteMany({})",
                "db.orders.drop()",
                "db.orders.aggregate([{ $out: \"copy\" }])",
            ],
        ),
        (
            &graph,
            &["MATCH (n) RETURN n", "MATCH (n {a: \"DELETE\"}) RETURN n"],
            &[
                "CREATE (n:A)",
                "CALL a.b()",
                "MATCH (n) WHERE n.a = 1 DELETE n",
            ],
            &["MATCH (n) DETACH DELETE n", "DROP INDEX a"],
        ),
        (
            &keys,
            &["GET a", "HGETALL a", "ZRANGE a 0 -1"],
            &["SET a 1", "SOMETHING"],
            &["FLUSHDB"],
        ),
    ];
    for (console, reading, changing, dangerous) in consoles {
        for text in reading {
            assert_eq!(command(console, text).access, Access::Read, "{text}");
        }
        for text in [changing, dangerous].concat() {
            let command = command(console, text);
            assert_eq!(command.access, Access::Write, "{text}");
            assert_eq!(
                command.danger.is_some(),
                dangerous.contains(&text),
                "{text}"
            );
        }
    }
}

#[test]
fn a_protected_store_runs_only_reading_commands() {
    let server = KeyServer::new();
    let store = connect(SESSIONS, &server);
    store.set_allows_changes(false);
    assert_eq!(run(&store, "SET a 1", 9), Err(Error::Protected));
    assert_eq!(server.items("a"), None);
    assert!(run(&store, "GET page:home", 9).is_ok());
    store.set_allows_changes(true);
    let done = Reply::Message("OK".to_owned());
    assert_eq!(run(&store, "SET a \"1 2\"", 9), Ok(vec![done]));
    assert_eq!(server.items("a"), Some(KeyItems::Text(b"1 2".into())));
}

#[test]
fn the_shell_reads_and_changes_documents() {
    let server = DocumentServer::new();
    let store = connect(CATALOG, &server);
    let replies = run(&store, "db.orders.find({ status: 'open' })", 150).unwrap();
    let counts = replies.iter().map(|reply| match reply {
        Reply::Documents(documents) => documents.len(),
        _ => 0,
    });
    assert_eq!(counts.sum::<usize>(), 150);
    assert_eq!(replies.last(), Some(&Reply::Truncated));

    let text = "db.orders.aggregate([{ $group: { _id: '$status', orders: { $sum: 1 } } }, \
                { $sort: { orders: -1 } }])";
    let replies = run(&store, text, 100).unwrap();
    let [Reply::Documents(groups)] = replies.as_slice() else {
        panic!("{replies:?}");
    };
    let sum: i64 = groups.iter().map(|group| number(group.get("orders"))).sum();
    assert_eq!((groups.len(), sum), (3, 2_400));

    let replies = run(&store, "db.orders.insertOne({ _id: 7 })", 9).unwrap();
    let message = |text: &str| Reply::Message(text.to_owned());
    assert_eq!(replies, [message("Inserted the document 7.")]);
    let replies = run(&store, "db.orders.findOne({ _id: 7 })", 9).unwrap();
    let document = Data::parse("{_id: 7}").unwrap();
    assert_eq!(replies, [Reply::Documents(vec![document])]);
    let replies = run(&store, "db.orders.findOne({ _id: 8 })", 9).unwrap();
    assert_eq!(replies, [message("No document fits the condition.")]);

    let replies = run(&store, "db.products.deleteMany({ stock: { $lt: 20 } })", 9).unwrap();
    assert!(matches!(&replies[..], [Reply::Message(text)] if text.starts_with("Deleted ")));
    let text = "db.products.countDocuments({ stock: { $lt: 20 } })";
    assert_eq!(
        run(&store, text, 9),
        Ok(vec![Reply::Value(Data::integer(0))])
    );
}

#[test]
fn a_wrong_command_has_a_position() {
    let store = connect(CATALOG, &DocumentServer::new());
    let Err(Error::Syntax(problem)) = run(&store, "let a = 1", 9) else {
        panic!("the shell does not run JavaScript");
    };
    assert!(problem.message.contains("JavaScript"), "{problem}");
    let Err(Error::Syntax(problem)) = run(&store, "db.orders.find({ a: })", 9) else {
        panic!("the value is missing");
    };
    assert_eq!(problem.range, 20..21);

    let store = connect(RECOMMENDATIONS, &GraphServer::new());
    let Err(Error::Server(problem)) = run(&store, "MATCH (n)\nRETRN n", 9) else {
        panic!("the server does not know the word");
    };
    assert_eq!((problem.position, problem.line), (Some(10), Some(1)));

    let store = connect(SESSIONS, &KeyServer::new());
    let error = run(&store, "FOO", 9).unwrap_err().to_string();
    assert_eq!(error, "unknown command 'FOO' (ERR)");
    let error = run(&store, "GET queue:emails", 9).unwrap_err().to_string();
    assert!(error.ends_with("(WRONGTYPE)"), "{error}");
}

#[test]
fn a_graph_of_one_customer_fits_a_screen() {
    let store = connect(RECOMMENDATIONS, &GraphServer::new());
    let replies = run(&store, SOLD, 100).unwrap();
    let (columns, paths) = rows(&replies);
    assert_eq!(columns, ["p"]);
    let mut nodes = std::collections::HashSet::new();
    let mut relationships = std::collections::HashSet::new();
    for path in paths {
        let [Data::Path(parts)] = path.as_slice() else {
            panic!("{path:?} is not a path");
        };
        for part in parts {
            match part {
                Data::Node(node) => drop(nodes.insert(&node.id)),
                Data::Relationship(step) => drop(relationships.insert(&step.id)),
                other => panic!("{other:?} is not a part of a path"),
            }
        }
    }
    assert!(
        (15..=25).contains(&relationships.len()),
        "{relationships:?}"
    );
    assert!((10..=25).contains(&nodes.len()), "{nodes:?}");
}

#[test]
fn a_node_has_neighbors() {
    let store = connect(RECOMMENDATIONS, &GraphServer::new());
    let text = "MATCH (n:Customer) WHERE n.name = \"Mina Sato\" RETURN n";
    let replies = run(&store, text, 9).unwrap();
    let Data::Node(node) = &rows(&replies).1[0][0] else {
        panic!("the row has no node");
    };
    let text = format!(
        "MATCH (n)-[r]-(m) WHERE elementId(n) = \"{}\" RETURN n, r, m LIMIT 5",
        node.id
    );
    let replies = run(&store, &text, 100).unwrap();
    assert_eq!(rows(&replies).0, ["n", "r", "m"]);
    assert_eq!(rows(&replies).1.len(), 5);
    let replies = run(
        &store,
        "MATCH (:Customer)-[r:BOUGHT]->() RETURN count(r)",
        9,
    );
    assert!(number(rows(&replies.unwrap()).1[0].first()) > 100);
    let replies = run(&store, "CREATE (n:Customer {name: 'Kai'})", 9);
    let message = "Created 1 node. Set 1 property. Added 1 label.";
    assert_eq!(replies, Ok(vec![Reply::Message(message.to_owned())]));
    let replies = run(&store, "MATCH (n:Customer) DETACH DELETE n", 9).unwrap();
    assert!(matches!(&replies[..], [Reply::Message(text)] if text.starts_with("Deleted 61 nodes")));
    let replies = run(&store, "MATCH (n:Customer) DETACH DELETE n", 9).unwrap();
    let message = "The statement changed nothing.".to_owned();
    assert_eq!(replies, [Reply::Message(message)]);
}

#[test]
fn a_table_shows_the_values_of_a_key() {
    let store = connect(SESSIONS, &KeyServer::new());
    let text = "ZRANGE ranking:products 0 2 WITHSCORES";
    let replies = run(&store, text, 9).unwrap();
    assert_eq!(rows(&replies).0, ["Member", "Score"]);
    assert_eq!(rows(&replies).1.len(), 3);
    let replies = run(&store, "ZRANGE ranking:products 0 -1", 9).unwrap();
    assert_eq!(
        (rows(&replies).0, replies.len()),
        (&["#".into(), "Value".into()][..], 2)
    );
    let replies = run(&store, r#"GET "cache:\xff\x00\x9c""#, 9).unwrap();
    assert!(matches!(&replies[..], [Reply::Value(Data::Typed(bytes))] if bytes.name == "Bytes"));
    assert_eq!(
        run(&store, "GET none", 9),
        Ok(vec![Reply::Value(Data::Null)])
    );
}

#[test]
fn the_history_has_no_password_and_the_names_complete() {
    let (catalog, graph, keys) = (DocumentServer::new(), GraphServer::new(), KeyServer::new());
    let consoles: [(&dyn Console, &str, &str, &str); 3] = [
        (
            &catalog,
            "db.createUser({ user: \"a\", pwd: \"secret\" })",
            "db.orders",
            "orders",
        ),
        (
            &graph,
            "ALTER USER a SET PASSWORD 'secret'",
            "MATCH (n:Cust",
            "Customer",
        ),
        (&keys, "AUTH secret", "GET rank", "ranking:products"),
    ];
    for (console, text, typed, name) in consoles {
        let masked = console.mask_secrets(text);
        assert!(
            !masked.contains("secret")
                && ["***", "<hidden>"]
                    .iter()
                    .any(|hidden| masked.contains(hidden)),
            "{masked}"
        );
        let suggestions = console.suggest(typed, typed.len(), None);
        assert_eq!(suggestions.candidates[0].insert, name);
        assert_eq!(suggestions.range.end, typed.len());
    }
}

#[test]
fn a_plan_does_not_run_the_command() {
    let server = DocumentServer::new();
    let text = "db.orders.deleteMany({})";
    let explained = server.explain(&command(&server, text), None, &Control::default());
    assert!(explained.unwrap().unwrap().get("queryPlanner").is_some());
    let place = Place::new(PlaceKind::Collection, ["shop", "orders"]);
    assert_eq!(server.documents_of(&place).len(), 2_400);
    let server = KeyServer::new();
    let explained = server.explain(&command(&server, "GET a"), None, &Control::default());
    assert_eq!(explained, Ok(None));
}
