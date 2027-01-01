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
/// The name in the list of the clients of the server.
const APPLICATION: &str = "Yorozu";

/// The signed-in connections to the server.
pub(super) struct Link {
    pub session: Session,
}

impl fmt::Debug for Link {
    /// The description of the driver is long, and could contain settings.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Link").finish_non_exhaustive()
    }
}

impl Link {
    /// Signs in. The caller limits the time.
    pub async fn connect(
        connector: &Connector,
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
        let session = builder.build().await;
        let session = session.map_err(|error| failure::sign_in(connector, error))?;
        Ok(Self { session })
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
    fn the_driver_uses_one_server() {
        let address = SocketAddr::from(([10, 0, 0, 1], 9042));
        let filter = OneServer::default();
        assert!(filter.accepts(NodeAddr::Untranslatable(address), 7));
        assert!(filter.accepts(NodeAddr::Translatable(address), 1));
        assert!(!filter.accepts(NodeAddr::Translatable(address), 2));
        assert!(filter.accepts(NodeAddr::Translatable(address), 1));
    }
}
