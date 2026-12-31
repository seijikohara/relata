//! An OpenSearch server with the indexes of the shop.
//!
//! A small server in this process answers the requests of the real connection. The window then
//! shows the texts that the user gets from Yorozu, and only the documents are invented.

#[path = "search/answers.rs"]
mod answers;
#[path = "search/cluster.rs"]
mod cluster;
#[path = "search/content.rs"]
mod content;
#[path = "search/host.rs"]
mod host;
#[path = "search/query.rs"]
mod query;

use std::{ops::Range, time::Duration};

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Command, Console, Control, Data, DataStore, DocumentChange,
    DocumentPage, DocumentQuery, Documents, Error, Language, Mark, Password, Permit, Place,
    PlaceEntry, Profile, Reply, Server, ServerInfo, Structure, Suggestions, SyntaxProblem, Target,
    Tls,
};

use super::{ELAPSED, Request, Sample};
use cluster::Cluster;
use host::Host;

/// The server, and the connection to it.
pub struct SearchEngine {
    // The connection closes before the server ends.
    store: DataStore,
    host: Host,
}

impl SearchEngine {
    fn start(cluster: Cluster) -> Self {
        let host = Host::start(cluster);
        let profile = Profile::new(Target::Search(Server {
            host: host::ADDRESS.to_owned(),
            port: host.port(),
            user: String::new(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        }));
        let store = DataStore::open(profile, Password::none(), &Control::default());
        Self {
            store: store.expect("the server of the example answers"),
            host,
        }
    }

    fn documents(&self) -> &dyn Documents {
        self.store.documents().expect("an index has documents")
    }
}

impl Sample<SearchEngine> {
    pub fn new() -> Self {
        Self::with(SearchEngine::start(content::create()))
    }

    /// Creates a server without an index of the user.
    pub fn empty() -> Self {
        Self::with(SearchEngine::start(content::create_empty()))
    }

    /// Sends a request like another user, and returns the status and the JSON of the answer.
    pub fn send(&self, method: &str, path: &str, body: &str) -> (u16, Data) {
        self.data().host.send(method, path, body)
    }

    /// Returns the method and the path of each request that changed something.
    pub fn changes(&self) -> Vec<String> {
        self.data().host.changes()
    }
}

impl Backend for Sample<SearchEngine> {
    fn info(&self) -> ServerInfo {
        self.data().store.info()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.request(Request::Places, control, |engine| {
            engine.store.places(parent, control)
        })
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.request(Request::Structure, control, |engine| {
            engine.store.structure(place, control)
        })
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }
}

impl Documents for Sample<SearchEngine> {
    fn example(&self, place: &Place) -> String {
        self.data().documents().example(place)
    }

    fn check(&self, filter: &str) -> Result<(), SyntaxProblem> {
        self.data().documents().check(filter)
    }

    fn page(
        &self,
        place: &Place,
        query: &DocumentQuery,
        after: Option<&Mark>,
        control: &Control,
    ) -> Result<DocumentPage, Error> {
        self.request(Request::Read, control, |engine| {
            let page = engine.documents().page(place, query, after, control)?;
            Ok(DocumentPage {
                elapsed: ELAPSED,
                ..page
            })
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        self.request(Request::Count, control, |engine| {
            engine.documents().count(place, filter, control)
        })
    }

    fn settle(&self, content: Data, is_new: bool) -> Result<Data, Error> {
        self.data().documents().settle(content, is_new)
    }

    fn plan(&self, place: &Place, changes: &[DocumentChange]) -> Result<ChangePlan, Error> {
        self.data().documents().plan(place, changes)
    }

    fn apply(
        &self,
        place: &Place,
        changes: &[DocumentChange],
        permit: Permit,
        control: &Control,
    ) -> Result<ChangeReport<DocumentChange>, Error> {
        self.request(Request::Apply, control, |engine| {
            engine.documents().apply(place, changes, permit, control)
        })
    }
}

impl Console for Sample<SearchEngine> {
    fn language(&self) -> Language {
        Language::SearchRequests
    }

    fn plan(&self, text: &str, selection: Range<usize>) -> Vec<Command> {
        self.data().store.console().plan(text, selection)
    }

    fn run(
        &self,
        command: &Command,
        place: Option<&Place>,
        limit: usize,
        permit: Option<Permit>,
        control: &Control,
        on_reply: &mut dyn FnMut(Reply),
    ) -> Result<Duration, Error> {
        self.request(Request::Run, control, |engine| {
            let console = engine.store.console();
            console.run(command, place, limit, permit, control, on_reply)?;
            Ok(ELAPSED)
        })
    }

    fn explain(
        &self,
        command: &Command,
        place: Option<&Place>,
        control: &Control,
    ) -> Result<Option<Data>, Error> {
        self.request(Request::Run, control, |engine| {
            engine.store.console().explain(command, place, control)
        })
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        self.data().store.console().suggest(text, offset, place)
    }

    fn mask_secrets(&self, text: &str) -> String {
        self.data().store.console().mask_secrets(text)
    }
}
