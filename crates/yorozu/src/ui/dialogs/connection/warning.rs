//! The warning about a password that everybody in the network can read.

use super::*;

/// The names of this computer. A request to them does not cross the network.
const LOCAL_HOSTS: [&str; 4] = ["localhost", "127.0.0.1", "::1", "[::1]"];

pub const READABLE_PASSWORD: &str = "The password crosses the network as readable text. Turn on \
                                     encryption, or use an SSH tunnel.";

impl Form {
    /// Returns whether the server gets the password as a readable text from the network.
    pub(super) fn sends_readable_password(&self, cx: &App) -> bool {
        // The other servers get only a proof of the password, or a signature.
        let sends_text = matches!(
            self.kind,
            DatabaseKind::Store(
                StoreKind::Redis | StoreKind::Neo4j | StoreKind::Search | StoreKind::Cassandra
            )
        );
        let read = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let host = read(&self.host);
        let is_remote = !host.is_empty()
            && !LOCAL_HOSTS
                .iter()
                .any(|local| host.eq_ignore_ascii_case(local));
        sends_text
            && self.encryption == Encryption::Off
            && read(&self.tunnel).is_empty()
            && is_remote
            && self.has_password(cx)
    }

    /// Returns whether the connection uses a password.
    fn has_password(&self, cx: &App) -> bool {
        match self.source {
            Source::None => false,
            Source::Ask | Source::Command => true,
            Source::Keychain => self.entered_password(cx).is_some() || self.has_saved_password(cx),
        }
    }

    /// Returns whether the Keychain has a password for the connection. A copy has a new
    /// identifier, so the Keychain has nothing for it.
    fn has_saved_password(&self, cx: &App) -> bool {
        let connections = self.connections.read(cx);
        self.saved.password == PasswordSource::Keychain
            && connections.entry(&self.saved.id).is_some()
    }
}
