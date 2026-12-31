//! Completes names with the structure of a server.

use yorozu_core::{CandidateKind, Catalog, Connection, Control};

use crate::{servers::write, shared::structure};

pub fn check_suggestions(connection: &Connection) {
    let session = connection.main();
    write(
        session,
        "CREATE TABLE parents (a int NOT NULL, b int NOT NULL, PRIMARY KEY (a, b))",
    );
    write(
        session,
        "CREATE TABLE children (id int NOT NULL PRIMARY KEY, x int, y int, \
         FOREIGN KEY (x, y) REFERENCES parents (a, b))",
    );
    write(
        session,
        "CREATE TABLE grandchildren (id int NOT NULL PRIMARY KEY, child int, \
         FOREIGN KEY (child) REFERENCES children (id))",
    );
    let children = structure(connection, "children");
    let schema = children.name.schema.clone();
    let keys = session.foreign_keys(&schema, &Control::default()).unwrap();
    let grandchildren = structure(connection, "grandchildren");
    let expected = [children.foreign_keys, grandchildren.foreign_keys].concat();
    let keys: Vec<_> = keys
        .into_iter()
        .filter(|key| key.table.name.ends_with("children"))
        .collect();
    assert_eq!(keys, expected);

    let mut catalog = Catalog::new(connection.engine(), vec![schema.clone()]);
    catalog.load(session, &schema, &Control::default()).unwrap();
    let suggest = |text: &str| catalog.suggest(text, text.len()).candidates;
    let related = suggest("SELECT * FROM children c JOIN ");
    let related: Vec<&str> = related[..2].iter().map(|item| &*item.insert).collect();
    assert_eq!(related, ["grandchildren", "parents"]);
    let condition = &suggest("SELECT * FROM children c JOIN parents ON ")[0];
    assert_eq!(condition.kind, CandidateKind::Condition);
    assert_eq!(condition.insert, "c.x = parents.a AND c.y = parents.b");
    assert_eq!(
        suggest("SELECT * FROM t WHERE x = children.")[0].insert,
        "id"
    );
}
