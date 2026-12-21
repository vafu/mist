use std::fmt::Debug;
use std::sync::Arc;

use async_trait::async_trait;

use crate::{Host, HostError};

/// A Mist extension that attaches to a running runtime.
///
/// Extensions register channel or protocol handlers and keep their own service
/// state. The host application that constructed the extension can obtain the
/// extension's service objects after [`Extension::attach`] returned.
#[async_trait]
pub trait Extension: Send + Sync + Debug {
    /// Returns a stable identifier for this extension. Used for composition
    /// validation, diagnostics, and startup error reporting.
    fn id(&self) -> String {
        std::any::type_name::<Self>().to_owned()
    }

    /// Registers handlers and initializes extension state.
    ///
    /// # Errors
    ///
    /// Returns an error when the extension cannot initialize (for example a
    /// required store cannot be opened).
    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), HostError>;

    /// Releases extension resources when the runtime shuts down.
    ///
    /// # Errors
    ///
    /// Returns an error when a resource cannot be released cleanly.
    async fn shutdown(&self) -> Result<(), HostError> {
        Ok(())
    }
}
