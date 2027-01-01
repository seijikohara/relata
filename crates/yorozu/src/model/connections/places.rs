//! The open databases without SQL, and the names of their places.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::{AppContext as _, Context, SharedString};
use yorozu_core::{Control, DataStore, Error, Opens, Place, PlaceEntry, PlaceKind, StoreKind};

use super::{Connections, Opened, Permission, State};
use crate::model::ConnectionId;

/// An open database without SQL.
#[derive(Debug)]
pub struct OpenStore {
    pub store: Arc<DataStore>,
    /// The places that the app read. The key is the place that contains them. The
    /// outermost places have the key `None`.
    lists: HashMap<Option<Place>, PlaceList>,
    pub(super) permission: Permission,
}

/// The places in another place.
#[derive(Clone, Debug, Default)]
pub struct PlaceList {
    /// `None` until the app has read the names.
    pub entries: Option<Arc<[PlaceEntry]>>,
    pub is_reading: bool,
    /// The reason why the app cannot read the names.
    pub problem: Option<SharedString>,
}

impl OpenStore {
    pub(super) fn new(store: DataStore) -> Self {
        Self {
            store: Arc::new(store),
            lists: HashMap::new(),
            permission: Permission::default(),
        }
    }

    /// Returns the places in another place, or `None` if the app did not try to read
    /// them.
    pub fn places(&self, parent: Option<&Place>) -> Option<&PlaceList> {
        self.lists.get(&parent.cloned())
    }

    /// Returns the places with documents or keys that the app read. The places of the
    /// product are not in the list.
    pub fn contents(&self) -> Vec<&PlaceEntry> {
        let entries = |parent: Option<&Place>| {
            let list = self.places(parent).and_then(|list| list.entries.as_deref());
            let entries = list.unwrap_or_default().iter();
            entries.filter(|entry| !entry.is_system)
        };
        entries(None)
            .flat_map(|entry| match entry.place.kind.opens() {
                Opens::Places => entries(Some(&entry.place)).collect(),
                Opens::Documents | Opens::Keys => vec![entry],
            })
            .collect()
    }

    /// Returns the outermost place that a command uses without a selection: the database
    /// of the connection, or the first one that does not belong to the product.
    ///
    /// The server can omit the database of the connection from its list, for example
    /// before the first document. The function never replaces it with another database. A
    /// search engine and DynamoDB have no databases. Each of their commands contains the name
    /// of an index or a table.
    pub fn default_place(&self) -> Option<Place> {
        let kind = match self.store.kind() {
            StoreKind::Redis => PlaceKind::KeySpace,
            StoreKind::MongoDb | StoreKind::Neo4j => PlaceKind::Database,
            StoreKind::Cassandra => PlaceKind::Namespace,
            StoreKind::Search | StoreKind::DynamoDb => return None,
        };
        if let Some(name) = self.store.info().database {
            return Some(Place::new(kind, [name]));
        }
        let entries = self.places(None)?.entries.as_ref()?;
        let entry = entries.iter().find(|entry| !entry.is_system)?;
        Some(entry.place.clone())
    }

    /// Returns whether a command would create the database. Only MongoDB creates a
    /// database without a command of its own.
    pub fn is_missing(&self, place: &Place) -> bool {
        let list = self.places(None).and_then(|list| list.entries.as_ref());
        let entry = list.map(|entries| entries.iter().find(|entry| entry.place == *place));
        match entry {
            Some(Some(entry)) => entry.is_missing(),
            Some(None) => self.store.kind() == StoreKind::MongoDb,
            // The app does not know the databases yet.
            None => false,
        }
    }
}

impl Connections {
    /// Returns the open database without SQL.
    pub fn store(&self, id: &str) -> Option<&OpenStore> {
        self.entry(id)?.store()
    }

    fn store_mut(&mut self, id: &str) -> Option<&mut OpenStore> {
        match &mut self.entry_mut(id)?.state {
            State::Store(open) => Some(open),
            _ => None,
        }
    }

    /// Uses a store that is open already. A test without a server needs the function.
    pub fn show_store(&mut self, id: &str, store: DataStore, cx: &mut Context<Self>) {
        self.finish(id.to_owned().into(), Opened::Store(store), cx);
    }

    /// Reads the places in another place, or the outermost places without `parent`.
    pub fn read_places(&mut self, id: &str, parent: Option<Place>, cx: &mut Context<Self>) {
        let Some(open) = self.store_mut(id) else {
            return;
        };
        let list = open.lists.entry(parent.clone()).or_default();
        if std::mem::replace(&mut list.is_reading, true) {
            return;
        }
        let store = open.store.clone();
        let reading = cx.background_spawn({
            let (store, parent) = (store.clone(), parent.clone());
            async move { store.places(parent.as_ref(), &Control::default()) }
        });
        let id = ConnectionId::from(id.to_owned());
        cx.spawn(async move |this, cx| {
            let result = reading.await;
            // The window can be closed.
            let _ = this.update(cx, |this, cx| {
                this.set_places(&id, &store, parent, result, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn set_places(
        &mut self,
        id: &str,
        store: &Arc<DataStore>,
        parent: Option<Place>,
        result: Result<Vec<PlaceEntry>, Error>,
        cx: &mut Context<Self>,
    ) {
        cx.notify();
        let is_same = |open: &&mut OpenStore| Arc::ptr_eq(&open.store, store);
        let Some(open) = self.store_mut(id).filter(is_same) else {
            return;
        };
        let is_outermost = parent.is_none();
        let list = open.lists.entry(parent).or_default();
        list.is_reading = false;
        match result {
            Ok(entries) => {
                list.entries = Some(entries.into());
                list.problem = None;
            }
            Err(error) => list.problem = Some(error.to_string().into()),
        }
        if !is_outermost {
            return;
        }
        // The tree shows the content of the default place at once. The other places
        // that the user opened can have changed too.
        let first = open.default_place();
        let places: Vec<Place> = open
            .places(None)
            .and_then(|list| list.entries.as_ref())
            .into_iter()
            .flat_map(|entries| entries.iter().map(|entry| &entry.place))
            .filter(|place| place.kind.opens() == Opens::Places)
            .filter(|place| first.as_ref() == Some(*place) || open.places(Some(*place)).is_some())
            .cloned()
            .collect();
        open.lists.retain(|parent, _| match parent {
            Some(parent) => places.contains(parent),
            None => true,
        });
        for place in places {
            self.read_places(id, Some(place), cx);
        }
    }
}
