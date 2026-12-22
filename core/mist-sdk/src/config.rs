//! Application configuration supplied by every Mist embedding.

/// Configuration for one Mist application instance.
///
/// The embedding application owns its identifiers and storage locations so
/// multiple applications can share the same SDK in one process without
/// colliding identities or secrets.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppConfig {
    /// Stable identifier of the embedding application.
    pub app_id: String,
    /// Explicit OS keyring/secret-service namespace used by the application.
    pub secret_namespace: String,
    /// Directory where the application keeps persistent Mist state.
    pub state_directory: String,
}

/// Failure while reading or writing application secrets.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum SecretStoreError {
    /// The primary store is temporarily unavailable; a fallback may be used.
    #[error("secret store unavailable: {reason}")]
    Unavailable { reason: String },
    /// Existing secret data is malformed or cannot be decrypted.
    #[error("stored secret is corrupt: {reason}")]
    Corrupt { reason: String },
    /// The underlying secret store failed for another reason.
    #[error("secret store failed: {reason}")]
    Failed { reason: String },
}

/// Pluggable secret storage for device identity and extension secrets.
#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait SecretStore: Send + Sync + std::fmt::Debug {
    /// Reads `key`, returning `None` when it is absent.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying store fails.
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, SecretStoreError>;

    /// Writes `key` with `value`.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying store fails.
    fn set(&self, key: String, value: Vec<u8>) -> Result<(), SecretStoreError>;

    /// Deletes `key` if present.
    ///
    /// # Errors
    ///
    /// Returns an error when the underlying store fails.
    fn delete(&self, key: String) -> Result<(), SecretStoreError>;
}
