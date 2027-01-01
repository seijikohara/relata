//! A Cassandra server with the orders and the customers of the shop.
//!
//! The server runs the statements that Yorozu writes, and a few statements of the console. The
//! connection of `yorozu_core` needs a real server, so the sample repeats its words.

#[path = "cassandra/changes.rs"]
mod changes;
#[path = "cassandra/content.rs"]
mod content;
#[path = "cassandra/cql.rs"]
pub mod cql;
#[path = "cassandra/filter.rs"]
mod filter;
#[path = "cassandra/parser.rs"]
pub mod parser;
#[path = "cassandra/run.rs"]
mod run;
#[path = "cassandra/structure.rs"]
mod structure;
#[path = "cassandra/table.rs"]
mod table;

use std::collections::{BTreeMap, BTreeSet};

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Console, Control, Data, Direction, DocumentChange,
    DocumentPage, DocumentQuery, Documents, Error, Mark, Permit, Place, PlaceEntry, PlaceKind,
    ServerInfo, Structure, SyntaxProblem,
};

use super::{ELAPSED, Request, Sample};
use parser::Selection;
use run::invalid;
use table::{Kind, Role, Table};

pub const KEYSPACE: &str = "shop";
const VERSION: &str = "5.0.9";

/// The tables by the name of the keyspace and their own name.
#[derive(Default)]
pub struct Keyspaces {
    tables: BTreeMap<[String; 2], Table>,
    /// The tables whose columns the connection read.
    known: BTreeSet<[String; 2]>,
    /// The number for the next calculated UUID.
    next: usize,
}

fn path_of(place: &Place) -> [String; 2] {
    [place.root().to_owned(), place.name().to_owned()]
}

/// Returns whether a keyspace belongs to the server.
fn is_system(keyspace: &str) -> bool {
    keyspace == "system" || keyspace.starts_with("system_")
}

impl Keyspaces {
    fn add(&mut self, keyspace: &str, name: &str, table: Table) {
        let path = [keyspace.to_owned(), name.to_owned()];
        self.tables.insert(path, table);
    }

    /// Returns the names of the keyspaces.
    pub fn names(&self) -> Vec<String> {
        let names: BTreeSet<&String> = self.tables.keys().map(|[name, _]| name).collect();
        names.into_iter().cloned().collect()
    }

    /// Returns the names of the tables and the views in a keyspace.
    pub fn names_in(&self, keyspace: &str) -> Vec<String> {
        let paths = self.tables.keys().filter(|[owner, _]| owner == keyspace);
        paths.map(|[_, name]| name.clone()).collect()
    }

    fn table(&self, path: &[String; 2]) -> Result<&Table, Error> {
        self.tables.get(path).ok_or_else(|| self.missing(path))
    }

    fn table_mut(&mut self, path: &[String; 2]) -> Result<&mut Table, Error> {
        if self.table(path)?.source.is_some() {
            return Err(invalid("Cannot directly modify a materialized view"));
        }
        let missing = self.missing(path);
        self.tables.get_mut(path).ok_or(missing)
    }

    fn missing(&self, [keyspace, name]: &[String; 2]) -> Error {
        invalid(
            match self.tables.keys().any(|[owner, _]| owner == keyspace) {
                true => format!("table {name} does not exist"),
                false => format!("keyspace {keyspace} does not exist"),
            },
        )
    }

    /// Returns a table whose columns the connection read.
    pub fn known(&self, path: &[String; 2]) -> Option<&Table> {
        let table = self.tables.get(path)?;
        self.known.contains(path).then_some(table)
    }

    /// Returns the names of the primary key if the connection read the columns.
    pub fn known_key(&self, path: &[String; 2]) -> Option<Vec<&'static str>> {
        let key = self.known(path)?.key();
        Some(key.map(|column| column.name).collect())
    }

    /// Returns the names of the columns that the connection read.
    pub fn known_columns(&self) -> Vec<String> {
        let tables = self.known.iter().filter_map(|path| self.tables.get(path));
        let names: BTreeSet<&str> = tables
            .flat_map(|table| table.columns.iter().map(|column| column.name))
            .collect();
        names.into_iter().map(str::to_owned).collect()
    }

    /// Returns the rows of a table, or the calculated ones of a view.
    fn rows(&self, path: &[String; 2]) -> Vec<Data> {
        let Some(table) = self.tables.get(path) else {
            return Vec::new();
        };
        match table.source {
            Some(source) => {
                let rows = self.rows(&[path[0].clone(), source.to_owned()]);
                rows.iter().map(|row| table.row(row)).collect()
            }
            None => table.rows.clone(),
        }
    }

    fn entries(&self, parent: Option<&Place>) -> Vec<PlaceEntry> {
        let entry = |place: Place| PlaceEntry {
            is_system: is_system(place.root()),
            place,
            count: None,
        };
        let Some(parent) = parent else {
            let names = self.names().into_iter();
            let places = names.map(|name| Place::new(PlaceKind::Namespace, [name]));
            return places.map(entry).collect();
        };
        let tables = self.tables.iter();
        let tables = tables.filter(|([owner, _], _)| owner == parent.name());
        let places = tables.map(|(path, table)| {
            let kind = match table.source {
                Some(_) => PlaceKind::View,
                None => PlaceKind::Table,
            };
            Place::new(kind, path.clone())
        });
        places.map(entry).collect()
    }
}

/// Writes an example condition for the partition key.
fn example(table: &Table) -> String {
    let key = table.key().filter(|column| column.role == Role::Partition);
    let parts = key.map(|column| {
        let value = match column.kind {
            Kind::Uuid => "6774a1c0-0000-4000-8000-000000000000",
            _ => "'a-42'",
        };
        format!("{} = {value}", cql::name(column.name))
    });
    parts.collect::<Vec<_>>().join(" AND ")
}

impl Sample<Keyspaces> {
    pub fn new() -> Self {
        Self::with(content::create())
    }

    /// Creates a server that has only its own keyspaces.
    pub fn empty() -> Self {
        Self::with(content::create_empty())
    }

    /// Adds the table `shelves` with a static column. The images do not need it.
    pub fn add_shelves(&self) {
        self.data().add(KEYSPACE, "shelves", content::shelves());
    }

    /// Runs a statement like another user, and returns the rows.
    pub fn execute(&self, text: &str) -> Vec<Vec<Data>> {
        let answer = self.data().run(text, None);
        let answer = answer.unwrap_or_else(|error| panic!("{text}: {error}"));
        answer.map(|(_, rows)| rows).unwrap_or_default()
    }
}

impl Backend for Sample<Keyspaces> {
    fn info(&self) -> ServerInfo {
        let has_shop = self.data().names().iter().any(|name| name == KEYSPACE);
        ServerInfo {
            product: "Apache Cassandra".to_owned(),
            version: VERSION.to_owned(),
            database: has_shop.then(|| KEYSPACE.to_owned()),
        }
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.request(Request::Places, control, |data| Ok(data.entries(parent)))
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.request(Request::Structure, control, |data| {
            if place.kind == PlaceKind::Namespace {
                return Ok(Structure::default());
            }
            let path = path_of(place);
            data.table(&path)?;
            data.known.insert(path.clone());
            Ok(structure::describe(data, &path, data.table(&path)?))
        })
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }
}

impl Documents for Sample<Keyspaces> {
    fn example(&self, place: &Place) -> String {
        let data = self.data();
        let table = data.known(&path_of(place));
        table.map_or_else(|| "id = 42".to_owned(), example)
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        filter::check(filter).map(drop)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let order = query.sort.iter();
        let order = order.map(|(name, order)| (name.clone(), *order == Direction::Descending));
        let selection = Selection {
            order: order.collect(),
            ..filter::read(&query.filter)?
        };
        let after = after.map(|Mark(key)| Data::parse(key)).transpose();
        let after = after.map_err(Error::Syntax)?;
        self.request(Request::Read, control, |data| {
            let path = path_of(place);
            let selected = data.select(&path, &selection);
            let (mut rows, is_reversed) = selected.map_err(filter::explain)?;
            data.known.insert(path.clone());
            let table = data.table(&path)?;
            if let Some(after) = &after {
                rows.retain(|row| table.compare(row, after, is_reversed).is_gt());
            }
            let has_more = rows.len() > query.page_size;
            rows.truncate(query.page_size);
            let documents: Vec<_> = rows.into_iter().map(|row| table.document(row)).collect();
            let last = documents.last().filter(|_| has_more);
            Ok(DocumentPage {
                next: last.map(|last| Mark(last.id.to_text())),
                documents,
                elapsed: ELAPSED,
            })
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let selection = filter::read(filter)?;
        self.request(Request::Count, control, |data| {
            let selected = data.select(&path_of(place), &selection);
            let (rows, _) = selected.map_err(filter::explain)?;
            Ok(rows.len() as u64)
        })
    }

    fn settle(&self, content: Data, _: bool) -> Result<Data, Error> {
        changes::settle(content, &mut self.data().next)
    }

    fn copy(&self, place: &Place, content: &Data) -> Data {
        let data = self.data();
        let table = data.known(&path_of(place));
        table.map_or_else(|| content.clone(), |table| changes::copy(table, content))
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        let mut plan = ChangePlan::default();
        for draft in changes::drafts(&self.data(), place, changes)?
            .into_iter()
            .flatten()
        {
            plan.commands.push(draft.text);
            let note = draft.note.filter(|note| !plan.notes.contains(note));
            plan.notes.extend(note);
        }
        plan.is_atomic = plan.commands.len() == 1;
        Ok(plan)
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        _: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        // The real connection also writes all statements before it sends the first one.
        let drafts = changes::drafts(&self.data(), place, changes)?;
        self.request(Request::Apply, control, |data| {
            changes::apply(data, &drafts)
        })
    }
}
