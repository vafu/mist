use std::fmt::Debug;
use std::sync::Arc;

use async_trait::async_trait;

use crate::HostError;

/// Handler for a raw Iroh transport protocol served by an extension.
///
/// This trait is transport-bound and available with the `iroh` feature. The
/// runtime dispatches incoming connections whose ALPN matches a registered
/// protocol handler, after verifying the remote endpoint is a paired device.
/// The extension owns the stream semantics on the connection.
#[async_trait]
pub trait ProtocolHandler: Send + Sync + Debug {
    /// Serves one incoming connection on the registered ALPN.
    async fn handle_connection(&self, connection: iroh::endpoint::Connection);
}

/// Transport-bound host capability for extensions that serve raw Iroh ALPNs.
pub trait IrohTransportHost: Send + Sync + Debug {
    /// Returns the Iroh endpoint owned by the runtime.
    fn endpoint(&self) -> iroh::Endpoint;

    /// Registers a raw protocol handler for `alpn` on the local endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when the ALPN is invalid or already registered.
    fn attach_protocol(
        &self,
        alpn: Vec<u8>,
        handler: Arc<dyn ProtocolHandler>,
    ) -> Result<(), HostError>;
}
