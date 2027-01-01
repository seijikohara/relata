//! A server whose requests arrive through the real connection.
//!
//! A small server in this process answers the requests of the connection. The window then
//! shows the texts that the user gets from Yorozu, and only the content is invented.

use std::{ops::Range, time::Duration};

use yorozu_core::{
    Backend, ChangePlan, ChangeReport, Command, Console, Control, Data, DataStore, DocumentChange,
    DocumentPage, DocumentQuery, Documents, Error, Language, Mark, Password, Permit, Place,
    PlaceEntry, Profile, Reply, Server, ServerInfo, Structure, Suggestions, SyntaxProblem, Target,
    Tls,
};

use super::{
    ELAPSED, Request, Sample,
    host::{self, Host, Service},
};

/// The server, and the connection to it.
pub struct Remote<S: Service> {
    // The connection closes before the server ends.
    store: DataStore,
    pub host: Host<S>,
}

impl<S: Service> Remote<S> {
    /// Starts a server, and opens a connection to it. `target` can complete the address.
    pub fn start(service: S, password: Password, target: impl Fn(Server) -> Target) -> Self {
        let host = Host::start(service);
        let profile = Profile::new(target(Server {
            host: host::ADDRESS.to_owned(),
            port: host.port(),
            user: String::new(),
            database: None,
            tls: Tls::Off,
            tunnel: None,
        }));
        let store = DataStore::open(profile, password, &Control::default());
        Self {
            store: store.expect("the server of the example answers"),
            host,
        }
    }

    fn documents(&self) -> &dyn Documents {
        self.store.documents().expect("the content has documents")
    }
}

impl<S: Service> Backend for Sample<Remote<S>> {
    fn info(&self) -> ServerInfo {
        self.data().store.info()
    }

    fn places(&self, parent: Option<&Place>, control: &Control) -> Result<Vec<PlaceEntry>, Error> {
        self.request(Request::Places, control, |remote| {
            remote.store.places(parent, control)
        })
    }

    fn structure(&self, place: &Place, control: &Control) -> Result<Structure, Error> {
        self.request(Request::Structure, control, |remote| {
            remote.store.structure(place, control)
        })
    }

    fn documents(&self) -> Option<&dyn Documents> {
        Some(self)
    }

    fn console(&self) -> &dyn Console {
        self
    }
}

impl<S: Service> Documents for Sample<Remote<S>> {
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
        self.request(Request::Read, control, |remote| {
            let page = remote.documents().page(place, query, after, control)?;
            Ok(DocumentPage {
                elapsed: ELAPSED,
                ..page
            })
        })
    }

    fn count(&self, place: &Place, filter: &str, control: &Control) -> Result<u64, Error> {
        self.request(Request::Count, control, |remote| {
            remote.documents().count(place, filter, control)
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
        self.request(Request::Apply, control, |remote| {
            remote.documents().apply(place, changes, permit, control)
        })
    }
}

impl<S: Service> Console for Sample<Remote<S>> {
    fn language(&self) -> Language {
        self.data().store.console().language()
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
        self.request(Request::Run, control, |remote| {
            let console = remote.store.console();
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
        self.request(Request::Run, control, |remote| {
            remote.store.console().explain(command, place, control)
        })
    }

    fn changes_names(&self, command: &Command) -> bool {
        self.data().store.console().changes_names(command)
    }

    fn suggest(&self, text: &str, offset: usize, place: Option<&Place>) -> Suggestions {
        self.data().store.console().suggest(text, offset, place)
    }

    fn mask_secrets(&self, text: &str) -> String {
        self.data().store.console().mask_secrets(text)
    }
}
