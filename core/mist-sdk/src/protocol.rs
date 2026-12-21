use std::fmt::Debug;

use async_trait::async_trait;

/// Handler for a raw transport protocol served by an extension.
///
/// The runtime dispatches incoming connections whose ALPN matches a
/// registered protocol handler, after verifying the remote endpoint is a
/// paired device. The extension owns the stream semantics on the connection.
#[async_trait]
pub trait ProtocolHandler: Send + Sync + Debug {
    /// Serves one incoming connection on the registered ALPN.
    async fn handle_connection(&self, connection: iroh::endpoint::Connection);
}
