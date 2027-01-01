//! A MongoDB server with one database for the shop.

#[path = "documents/changes.rs"]
mod changes;
#[path = "documents/content.rs"]
mod content;
#[path = "documents/structure.rs"]
mod structure;

use std::collections::{BTreeMap, BTreeSet};

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Console, Control, Data, Document, DocumentChange,
    DocumentPage, DocumentQuery, Documents, Error, Mark, Permit, Place, PlaceEntry, PlaceKind,
    ServerInfo, Structure, SyntaxProblem, store::mongo::write_changes,
};

use super::{
    Request, Sample,
    condition::{self, Condition, Missing},
};

pub const DATABASE: &str = "shop";
const SYSTEM_DATABASE: &str = "admin";
/// The database of another app on the same server.
const OTHER_DATABASE: &str = "crm";
const VERSION: &str = "8.3.4";
const EXAMPLE: &str = r#"{ status: "open", total: { $gt: 100 } }"#;
/// The view with the sums of each month. The server calculates it for every request.
const TOTALS: &str = "order_totals";
const ID: &str = "_id";

/// The collections by the name of the database and their own name.
pub struct Collections {
    stored: BTreeMap<[String; 2], Collection>,
    /// The number for the identifier of the next document.
    next: usize,
}

struct Collection {
    kind: PlaceKind,
    documents: Vec<Data>,
}

impl Collections {
    /// Returns the databases. As on a real server, a database without a collection does not
    /// exist, and the list also has the database of the connection.
    fn databases(&self) -> Vec<PlaceEntry> {
        let stored: BTreeSet<&str> = self.stored.keys().map(|path| path[0].as_str()).collect();
        let mut names = stored.clone();
        names.insert(DATABASE);
        names
            .into_iter()
            .map(|name| PlaceEntry {
                place: Place::new(PlaceKind::Database, [name]),
                count: (!stored.contains(name)).then_some(0),
                is_system: name == SYSTEM_DATABASE,
            })
            .collect()
    }

    fn entries(&self, database: &str) -> Vec<PlaceEntry> {
        let stored = self.stored.iter().filter(|(path, _)| path[0] == database);
        let mut entries: Vec<PlaceEntry> = stored
            .map(|(path, collection)| PlaceEntry {
                place: Place::new(collection.kind, path.clone()),
                // The server knows no count without reading all measurements.
                count: (collection.kind == PlaceKind::Collection)
                    .then_some(collection.documents.len() as u64),
                is_system: path[1].starts_with("system."),
            })
            .collect();
        if database == DATABASE && !entries.is_empty() {
            entries.push(PlaceEntry {
                place: Place::new(PlaceKind::View, [DATABASE, TOTALS]),
                count: None,
                is_system: false,
            });
        }
        entries.sort_by(|left, right| left.place.path.cmp(&right.place.path));
        entries
    }

    /// Returns the documents of a collection or of the view. An unknown collection is
    /// empty, as on a real server.
    pub fn read(&self, database: &str, name: &str) -> Vec<Data> {
        if (database, name) == (DATABASE, TOTALS) {
            return content::order_totals(&self.read(DATABASE, "orders"));
        }
        let path = [database.to_owned(), name.to_owned()];
        let collection = self.stored.get(&path);
        collection.map_or_else(Vec::new, |collection| collection.documents.clone())
    }

    fn read_place(&self, place: &Place) -> Vec<Data> {
        self.read(place.root(), place.name())
    }

    fn documents_mut(&mut self, database: &str, name: &str) -> &mut Vec<Data> {
        let path = [database.to_owned(), name.to_owned()];
        let collection = self.stored.entry(path).or_insert(Collection {
            kind: PlaceKind::Collection,
            documents: Vec::new(),
        });
        &mut collection.documents
    }

    /// Returns the names of the collections and of the view.
    pub fn names(&self, database: &str) -> Vec<String> {
        let entries = self.entries(database).into_iter();
        entries.map(|entry| entry.place.name().to_owned()).collect()
    }

    /// Adds a document, and returns its identifier.
    pub fn insert(&mut self, database: &str, name: &str, document: &Data) -> Data {
        let document = changes::settle(document.clone(), true, &mut self.next);
        let id = id_of(&document);
        self.documents_mut(database, name).push(document);
        id
    }

    /// Deletes the documents of a condition, and returns their number.
    pub fn delete(&mut self, database: &str, name: &str, conditions: &[Condition]) -> usize {
        let documents = self.documents_mut(database, name);
        let count = documents.len();
        documents.retain(|document| !fits(document, conditions));
        count - documents.len()
    }
}

/// Returns whether a document fits all conditions.
pub fn fits(document: &Data, conditions: &[Condition]) -> bool {
    conditions
        .iter()
        .all(|condition| condition.accepts(document))
}

fn id_of(document: &Data) -> Data {
    document.get(ID).cloned().unwrap_or(Data::Null)
}

impl Sample<Collections> {
    pub fn new() -> Self {
        Self::with(content::create())
    }

    /// Creates a server that has only the database of another app. The database of the
    /// connection does not exist yet.
    pub fn without_shop() -> Self {
        let mut data = content::create();
        let stored = std::mem::take(&mut data.stored).into_iter();
        let stored = stored.map(|([database, name], collection)| match database.as_str() {
            DATABASE => ([OTHER_DATABASE.to_owned(), name], collection),
            _ => ([database, name], collection),
        });
        data.stored = stored.collect();
        Self::with(data)
    }

    /// Changes a field like another user.
    pub fn change(&self, place: &Place, id: &Data, name: &str, value: Data) {
        let mut data = self.data();
        let documents = data.documents_mut(place.root(), place.name());
        let document = documents.iter_mut().find(|document| id_of(document) == *id);
        let Some(Data::Object(fields)) = document else {
            panic!("no document has the identifier {}", id.to_text());
        };
        match fields.iter_mut().find(|(field, _)| field == name) {
            Some((_, current)) => *current = value,
            None => fields.push((name.to_owned(), value)),
        }
    }

    /// Replaces a complete document like another user, or adds it.
    pub fn put(&self, place: &Place, document: Data) {
        let mut data = self.data();
        let documents = data.documents_mut(place.root(), place.name());
        let id = id_of(&document);
        match documents.iter_mut().find(|stored| id_of(stored) == id) {
            Some(stored) => *stored = document,
            None => documents.push(document),
        }
    }

    /// Removes the identifiers of all documents. A collection of the server itself can have
    /// such documents.
    pub fn remove_identifiers(&self, place: &Place) {
        let mut data = self.data();
        for document in data.documents_mut(place.root(), place.name()) {
            if let Data::Object(fields) = document {
                fields.retain(|(name, _)| name != ID);
            }
        }
    }

    /// Deletes a document like another user.
    pub fn delete(&self, place: &Place, id: &Data) {
        let mut data = self.data();
        let documents = data.documents_mut(place.root(), place.name());
        documents.retain(|document| id_of(document) != *id);
    }

    /// Returns the documents that the server stores now.
    pub fn documents_of(&self, place: &Place) -> Vec<Data> {
        self.data().read_place(place)
    }
}

impl Backend for Sample<Collections> {
    fn info(&self) -> ServerInfo {
        ServerInfo {
            product: "MongoDB".to_owned(),
            version: VERSION.to_owned(),
            database: Some(DATABASE.to_owned()),
        }
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.request(Request::Places, control, |data| {
            Ok(match parent {
                Some(parent) => data.entries(parent.name()),
                None => data.databases(),
            })
        })
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.request(Request::Structure, control, |data| {
            Ok(structure::describe(place, &data.read_place(place)))
        })
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }
}

impl Documents for Sample<Collections> {
    fn example(&self, _: &Place) -> String {
        EXAMPLE.to_owned()
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        condition::read(filter).map(drop)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        let conditions = condition::read(&query.filter).map_err(Error::Syntax)?;
        self.request(Request::Read, control, |data| {
            let documents = data.read_place(place).into_iter();
            let documents = documents
                .filter(|document| fits(document, &conditions))
                .map(|value| Document {
                    id: id_of(&value),
                    value,
                    version: None,
                });
            condition::page(documents, query, Missing::First, after)
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        let conditions = condition::read(filter).map_err(Error::Syntax)?;
        self.request(Request::Count, control, |data| {
            let documents = data.read_place(place);
            let found = documents
                .iter()
                .filter(|document| fits(document, &conditions));
            Ok(found.count() as u64)
        })
    }

    fn settle(&self, content: Data, is_new: bool) -> Result<Data, Error> {
        Ok(changes::settle(content, is_new, &mut self.data().next))
    }

    fn compares_document(&self, before: &Document, after: &Data) -> bool {
        changes::compares_document(&before.value, after)
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        Ok(ChangePlan {
            commands: write_changes(place, changes)?,
            notes: Vec::new(),
            // Only a group of servers has transactions.
            is_atomic: false,
        })
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        _: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        // The real app also checks all changes before the first one.
        write_changes(place, changes)?;
        self.request(Request::Apply, control, |data| {
            changes::apply(data, place, changes)
        })
    }
}
