//! Shared runtime startup error contract.

use thiserror::Error;

/// Failure while constructing or configuring a Mist runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum StartupError {
    /// Persisted state could not be opened or validated.
    #[error("failed to open Mist state: {reason}")]
    Storage { reason: String },
    /// Device identity or extension secrets could not be read or written.
    #[error("failed to access Mist secrets: {reason}")]
    Secret { reason: String },
    /// The runtime could not obtain a Tokio executor for binding/tasks.
    #[error("failed to run Mist runtime executor: {reason}")]
    Executor { reason: String },
    /// Iroh or a configured host transport could not bind the endpoint.
    #[error("failed to bind the Mist runtime: {reason}")]
    Bind { reason: String },
    /// An extension failed to initialize or attach.
    #[error("failed to initialize extension {name}: {reason}")]
    Extension { name: String, reason: String },
}

/// Failure while shutting down extensions of a running runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum ShutdownError {
    /// One or more extensions failed to release resources.
    #[error("extension shutdown failed: {reason}")]
    Extension { reason: String },
}
