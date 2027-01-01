//! Opens the connections to one server.
//!
//! The driver finds all servers of the cluster, but the Mac of the user often cannot reach
//! them. Yorozu sends every request to the server of the connection settings.

use std::{
    fmt,
    future::Future,
    net::SocketAddr,
    num::NonZeroUsize,
    pin::Pin,
    sync::{Arc, Mutex},
};

use scylla::{
    client::{
        PoolSize, SelfIdentity, execution_profile::ExecutionProfile, session::Session,
        session_builder::SessionBuilder,
    },
    cluster::{NodeAddr, metadata::Peer},
    errors::TranslationError,
    policies::{
        address_translator::{AddressTranslator, UntranslatedPeer},
        host_filter::HostFilter,
        retry::FallthroughRetryPolicy,
    },
    statement::{Consistency, SerialConsistency},
};
use secrecy::{ExposeSecret as _, SecretString};
use tokio_util::sync::CancellationToken;

use super::failure;
use crate::{
    Error,
    connection::{Connector, lock},
    tls,
};

/// The connections for requests. A large answer does not delay a small one on the other
/// connection. The driver opens one more connection for its own requests.
const CONNECTIONS: NonZeroUsize = NonZeroUsize::new(2).unwrap();
/// The number of the keyspaces with connections of their own. The connections of the keyspace
/// that nobody used for the longest time end first.
const MAX_KEYSPACES: usize = 4;
/// The name in the list of the clients of the server.
const APPLICATION: &str = "Yorozu";

/// The signed-in connections to the server.
pub(super) struct Link {
    pub session: Session,
    /// The port that the connections lead to. A new SSH tunnel has another port.
    pub port: u16,
}

impl fmt::Debug for Link {
    /// The description of the driver is long, and could contain settings.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Link").finish_non_exhaustive()
    }
}

/// The connections of the last keyspaces. The protocol selects the keyspace for a complete
/// connection, so two keyspaces never share one.
#[derive(Debug)]
pub(super) struct Recent<L>(Vec<(Option<String>, L)>);

impl<L> Default for Recent<L> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<L: Clone> Recent<L> {
    /// Returns the connections of a keyspace. `None` stands for connections without a keyspace.
    pub fn get(&mut self, keyspace: Option<&str>) -> Option<L> {
        let index = self.position(keyspace)?;
        let entry = self.0.remove(index);
        let link = entry.1.clone();
        self.0.push(entry);
        Some(link)
    }

    /// Replaces the connections of a keyspace.
    pub fn insert(&mut self, keyspace: Option<&str>, link: L) {
        if let Some(index) = self.position(keyspace) {
            self.0.remove(index);
        }
        self.0.push((keyspace.map(str::to_owned), link));
        // Every operation except the console uses the connections without a keyspace.
        let count = self.0.iter().filter(|(name, _)| name.is_some()).count();
        if count > MAX_KEYSPACES
            && let Some(index) = self.0.iter().position(|(name, _)| name.is_some())
        {
            self.0.remove(index);
        }
    }

    /// Forgets the connections that a function does not accept.
    pub fn keep(&mut self, accept: impl Fn(&L) -> bool) {
        self.0.retain(|(_, link)| accept(link));
    }

    fn position(&self, keyspace: Option<&str>) -> Option<usize> {
        self.0
            .iter()
            .position(|(name, _)| name.as_deref() == keyspace)
    }
}

impl Link {
    /// Signs in. The caller limits the time. The keyspace is for tables without a keyspace.
    pub async fn connect(
        connector: &Connector,
        keyspace: Option<&str>,
        password: Option<&SecretString>,
        token: &CancellationToken,
    ) -> Result<Self, Error> {
        let server = connector.profile.server().ok_or(Error::Closed)?;
        let tls = tls::client_config_for(&server.tls, &server.host)?;
        // A name can have several addresses. The first connection finds the one that answers,
        // and explains a failure better than the driver.
        let stream = connector.open_stream(server, token).await?;
        let address = stream
            .peer_addr()
            .map_err(|error| connector.unreachable(error.to_string()))?;
        drop(stream);
        let settings = ExecutionProfile::builder()
            .consistency(Consistency::LocalQuorum)
            .serial_consistency(Some(SerialConsistency::LocalSerial))
            // The user decides how long a request can run.
            .request_timeout(None)
            .retry_policy(Arc::new(FallthroughRetryPolicy))
            .speculative_execution_policy(None)
            .build();
        let mut builder = SessionBuilder::new()
            .known_node_addr(address)
            .address_translator(Arc::new(Route(address)))
            .host_filter(Arc::new(OneServer::default()))
            .tls_context(tls.map(Arc::new))
            .connection_timeout(connector.profile.connect_timeout)
            .pool_size(PoolSize::PerHost(CONNECTIONS))
            .disallow_shard_aware_port(true)
            .fetch_schema_metadata(false)
            .auto_await_schema_agreement(false)
            .refresh_metadata_on_auto_schema_agreement(false)
            .driver_config_reporting(false)
            .custom_identity(SelfIdentity::new().with_application_name(APPLICATION))
            .default_execution_profile_handle(settings.into_handle());
        if !server.user.is_empty() {
            let password = password.map_or("", |password| password.expose_secret());
            builder = builder.user(&server.user, password);
        }
        if let Some(keyspace) = keyspace {
            // The driver selects the keyspace also for each later connection.
            builder = builder.use_keyspace(keyspace, true);
        }
        let session = builder.build().await;
        let session = session.map_err(|error| failure::sign_in(connector, error))?;
        Ok(Self {
            session,
            port: address.port(),
        })
    }
}

/// Leads every connection to the address of the settings. The address that a server
/// publishes differs behind an SSH tunnel, in a container, and in a private network.
struct Route(SocketAddr);

impl AddressTranslator for Route {
    fn translate_address<'a, 'b, 'c>(
        &'a self,
        _: &'b UntranslatedPeer<'_>,
    ) -> Pin<Box<dyn Future<Output = Result<SocketAddr, TranslationError>> + Send + 'c>>
    where
        'a: 'c,
        'b: 'c,
        Self: 'c,
    {
        Box::pin(async { Ok(self.0) })
    }
}

/// Accepts one server of the cluster, so the driver opens connections only for it. [`Route`]
/// leads the connections of any server to the same address, so the first one is sufficient.
#[derive(Default)]
struct OneServer {
    /// The identifier of the accepted server.
    accepted: Mutex<Option<u128>>,
}

impl OneServer {
    fn accepts(&self, address: NodeAddr, id: u128) -> bool {
        match address {
            NodeAddr::Translatable(_) => *lock(&self.accepted).get_or_insert(id) == id,
            // The driver invents an identifier if it cannot read the list of the servers. The
            // server of the settings is then the only one.
            _ => true,
        }
    }
}

impl HostFilter for OneServer {
    fn accept(&self, peer: &Peer) -> bool {
        self.accepts(peer.address, peer.host_id.as_u128())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_keyspaces_keep_their_connections() {
        let mut links = Recent::default();
        links.insert(None, 0);
        for (number, keyspace) in ["a", "b", "c", "d"].into_iter().enumerate() {
            links.insert(Some(keyspace), number + 1);
        }
        assert_eq!(links.get(Some("a")), Some(1));
        links.insert(Some("e"), 5);
        assert_eq!(links.get(Some("b")), None);
        assert_eq!(links.get(None), Some(0));
        links.insert(Some("a"), 6);
        let left = ["a", "c", "d", "e"].map(|keyspace| links.get(Some(keyspace)));
        assert_eq!(left, [Some(6), Some(3), Some(4), Some(5)]);
    }

    #[test]
    fn a_new_port_ends_the_connections_to_the_old_one() {
        let mut links = Recent::default();
        for (keyspace, port) in [(None, 1), (Some("a"), 1), (Some("b"), 2)] {
            links.insert(keyspace, port);
        }
        links.keep(|port| *port == 2);
        let left = [None, Some("a"), Some("b")].map(|keyspace| links.get(keyspace));
        assert_eq!(left, [None, None, Some(2)]);
    }

    #[test]
    fn the_driver_uses_one_server() {
        let address = SocketAddr::from(([10, 0, 0, 1], 9042));
        let filter = OneServer::default();
        assert!(filter.accepts(NodeAddr::Untranslatable(address), 7));
        assert!(filter.accepts(NodeAddr::Translatable(address), 1));
        assert!(!filter.accepts(NodeAddr::Translatable(address), 2));
        assert!(filter.accepts(NodeAddr::Translatable(address), 1));
    }
}
