//! Connects to databases, reads their structure, and runs statements.
//!
//! 1. Describe a database with a [`Profile`], and give the secret in a
//!    [`Password`]. This crate never stores or logs a password.
//! 2. [`Connection::open`] signs in. The connection starts the SSH tunnel, owns
//!    the main [`Session`], and opens more sessions, one for each SQL editor.
//! 3. [`Session::schemas`], [`Session::relations`], and [`Session::table`] read
//!    the structure. [`Session::create_statement`] returns the SQL of an object.
//! 4. [`Session::table_page`] reads the rows of a table in pages.
//! 5. [`Session::run`] runs a [`Statement`] and sends each [`Event`] to the
//!    caller. A result pauses at a limit, and [`Outcome::rest`] continues it.
//! 6. [`Session::apply`] runs changes in one transaction.
//! 7. [`Connection::close`] ends all sessions and the tunnel. Call it before the
//!    app ends.
//!
//! Every function that receives a [`Control`] blocks, so call it in a background
//! thread that does not belong to tokio. Another thread can call
//! [`Control::cancel`] at any time. It also stops the work of the server.
//! Sessions reconnect once by themselves, but never inside a transaction. The
//! first statement of the user after a reconnection fails with
//! [`Error::SettingsLost`], because the settings of the session are gone.
//!
//! ```
//! use yorozu_core::{Connection, Control, Event, Password, Profile, Statement, Target, Value};
//!
//! # let folder = tempfile::tempdir()?;
//! # let file = folder.path().join("sales.db");
//! # std::fs::write(&file, "")?;
//! let profile = Profile::new(Target::Sqlite(file));
//! let control = Control::default();
//! let connection = Connection::open(profile, Password::none(), &control)?;
//! let statement = Statement::read("SELECT 1 AS id UNION SELECT 2");
//! let mut rows = Vec::new();
//! let outcome = connection.main().run(&statement, 1, &control, &mut |event| {
//!     if let Event::Rows(more) = event {
//!         rows.extend(more);
//!     }
//! })?;
//! assert_eq!(rows, [[Value::Integer(1)]]);
//! assert!(outcome.rest.is_some());
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

//! # Work with rows and scripts
//!
//! - [`ChangeSet`] collects the edits of a table with undo and redo.
//!   [`ChangeSet::statements`] shows the SQL, and [`Session::apply_changes`] runs
//!   it. [`Applied::undo`] contains the changes that restore the old rows.
//!   [`ColumnDefinition::parse`] reads a value that the user typed.
//! - [`plan_script`] returns the statements that run for a selection, with the
//!   dangers and the refusals of a protected connection.
//! - [`compare_rows`], [`compare_tables`], and [`compare_table_lists`] find the
//!   differences between two results, two tables, and two schemas.
//! - [`Catalog`] keeps the names of a database, and [`Catalog::suggest`]
//!   completes them while the user types.
//! - [`Session::export_table`] and [`Session::export`] write a file, and
//!   [`Exporter`] writes rows into any output. [`ImportOptions::guess`],
//!   [`Import`], and [`Session::import`] read a file.
//!
//! ```
//! use yorozu_core::{
//!     Catalog, ChangeSet, Connection, Control, Format, Password, Profile, Statement, TableName,
//!     TableQuery, Target, Value,
//! };
//!
//! # let folder = tempfile::tempdir()?;
//! # let file = folder.path().join("sales.db");
//! # std::fs::write(&file, "")?;
//! let control = Control::default();
//! let profile = Profile::new(Target::Sqlite(file));
//! let connection = Connection::open(profile, Password::none(), &control)?;
//! let session = connection.main();
//! let create = Statement::write("CREATE TABLE orders (id INTEGER PRIMARY KEY, note TEXT)");
//! session.run(&create, 1, &control, &mut |_| {})?;
//! let name = TableName {
//!     schema: "main".to_owned(),
//!     name: "orders".to_owned(),
//! };
//! let table = session.table(&name, &control)?;
//!
//! let mut changes = ChangeSet::new(connection.engine(), &table)?;
//! changes.insert([(1, Value::Text("new".to_owned()))]);
//! let applied = session.apply_changes(&changes, &control)?;
//! changes.finish();
//! assert!(applied.undo.is_some());
//!
//! let path = folder.path().join("orders.csv");
//! let query = TableQuery::default();
//! session.export_table(&table, &query, &Format::Csv, &path, &control, &mut |_| {})?;
//! assert_eq!(std::fs::read_to_string(&path)?, "id,note\n1,new\n");
//!
//! let mut catalog = Catalog::new(connection.engine(), vec!["main".to_owned()]);
//! catalog.load(session, "main", &control)?;
//! let suggestions = catalog.suggest("SELECT * FROM ord", 17);
//! assert_eq!(suggestions.candidates[0].insert, "orders");
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

mod array;
mod browse;
mod changes;
mod compare;
mod connection;
mod control;
mod data;
mod engine;
mod error;
mod exchange;
mod flush;
mod http;
mod input;
mod link;
mod mysql;
mod password;
mod postgres;
mod profile;
mod script;
mod session;
mod sql_server;
mod sqlite;
pub mod store;
mod structure;
mod suggest;
mod tls;
mod tunnel;
mod value;
mod worker;
mod writer;

pub use browse::{Comparison, Condition, Direction, Filter, Page, Position, TableQuery, Test};
pub use changes::{
    Applied, CellChange, ChangeKind, ChangeSet, NewRow, NotEditable, RowChange, RowState, Summary,
};
pub use compare::{
    ChangedRow, ColumnPair, Coverage, Difference, Property, ResultSet, RowComparison, Side,
    TableComparison, TableListComparison, compare_rows, compare_table_lists, compare_tables,
};
pub use connection::{Connection, ServerInfo};
pub use control::Control;
pub use data::{Data, Fields, Node, Relationship, SyntaxProblem, Typed, field};
pub use engine::Engine;
pub use error::{Error, ServerError};
pub use exchange::{
    CHANGE_SET_ROWS, Delimiter, Exporter, Format, Import, ImportCheck, ImportOptions,
    ImportPreview, ImportProblem, ImportedRows, InsertTarget, TextEncoding, export_rows,
};
pub use flush::flush;
pub use input::InvalidValue;
pub use password::Password;
pub use profile::{Cluster, DatabaseKind, Profile, Server, Target, Tls, Tunnel};
pub use script::{Refusal, ScriptStatement, plan_script};
pub use session::{
    Access, Change, Cursor, DEFAULT_LIMIT, Event, Notice, Outcome, Session, Statement,
};
#[doc(inline)]
pub use store::{
    Backend, ChangePlan, ChangeReport, Command, Console, DataStore, Document, DocumentChange,
    DocumentPage, DocumentQuery, Documents, KeyChange, KeyContent, KeyEntry, KeyItems, KeyKind,
    KeyName, KeyPage, KeyQuery, Keys, Language, Listing, Mark, Opens, Permit, Place, PlaceEntry,
    PlaceKind, Reply, StoreKind, StreamEntry, Structure, TypeName,
};
pub use structure::{
    ColumnDefinition, DistantReference, ForeignKey, Index, Object, Relation, RelationKind, Routine,
    RoutineKind, Schema, TableName, TableStructure, Trigger,
};
pub use suggest::{Candidate, CandidateKind, Catalog, Suggestions};
pub use value::{Column, Kind, Row, Value};
