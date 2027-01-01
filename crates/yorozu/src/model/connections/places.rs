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
    /// The outermost place that the app uses if the connection selects none. It stays the same
    /// while it exists, also after the user creates a place before it.
    first: Option<Place>,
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
    /// Whether the names can have changed after the start of the reading, so the app reads
    /// them once more.
    is_outdated: bool,
}

impl OpenStore {
    pub(super) fn new(store: DataStore) -> Self {
        Self {
            store: Arc::new(store),
            lists: HashMap::new(),
            first: None,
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
        match self.store.info().database {
            Some(name) => Some(Place::new(kind, [name])),
            None => self.first.clone(),
        }
    }

    /// Selects the first place that does not belong to the product, unless the previous one
    /// still exists.
    fn update_first(&mut self, entries: &[PlaceEntry]) {
        let mut places = entries
            .iter()
            .filter(|entry| !entry.is_system)
            .map(|entry| &entry.place);
        let first = self.first.as_ref();
        if !places.clone().any(|place| Some(place) == first) {
            self.first = places.next().cloned();
        }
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

    /// Reads the places in another place, or the outermost places without `parent`. During
    /// another reading of the same places, the app reads once more at its end.
    pub fn read_places(&mut self, id: &str, parent: Option<Place>, cx: &mut Context<Self>) {
        let Some(open) = self.store_mut(id) else {
            return;
        };
        let list = open.lists.entry(parent.clone()).or_default();
        if std::mem::replace(&mut list.is_reading, true) {
            list.is_outdated = true;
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
        let list = open.lists.entry(parent.clone()).or_default();
        list.is_reading = false;
        let is_outdated = std::mem::take(&mut list.is_outdated);
        match result {
            Ok(entries) => {
                list.entries = Some(entries.as_slice().into());
                list.problem = None;
                if is_outermost {
                    open.update_first(&entries);
                }
            }
            Err(error) => list.problem = Some(error.to_string().into()),
        }
        if is_outdated {
            self.read_places(id, parent, cx);
            return;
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
        // A place that does not exist any more can return. Its row is then open as before, so
        // the app keeps the list without its names.
        for (parent, list) in &mut open.lists {
            if parent
                .as_ref()
                .is_some_and(|parent| !places.contains(parent))
            {
                list.entries = None;
                list.problem = None;
            }
        }
        for place in places {
            self.read_places(id, Some(place), cx);
        }
    }
}
