use std::fmt::Debug;
use std::path::PathBuf;

use async_trait::async_trait;
use thiserror::Error;

uniffi::custom_type!(PathBuf, String, {
    remote,
    lower: |path| path.to_string_lossy().into_owned(),
    try_lift: |value| Ok(PathBuf::from(value)),
});

/// Access level granted to a device for one vault.
///
/// Replication access and decryption access are separate: every member
/// receives the vault key, but a read-only member cannot publish records.
#[derive(Clone, Copy, Debug, Eq, PartialEq, uniffi::Enum)]
pub enum VaultAccess {
    /// Receive and decrypt replicated records without publishing.
    Read,
    /// Receive, decrypt, and publish records.
    Write,
}

/// One vault known to the local runtime.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct Vault {
    /// Replicated vault namespace identifier.
    pub vault_id: String,
    /// User-visible vault name.
    pub name: String,
    /// Local device's access level.
    pub access: VaultAccess,
}

/// One device's membership in a vault.
#[derive(Clone, Debug, Eq, PartialEq, uniffi::Record)]
pub struct VaultMember {
    /// Vault namespace identifier.
    pub vault_id: String,
    /// Member device endpoint identifier.
    pub endpoint_id: String,
    /// Member device metadata.
    pub device: crate::DeviceInfo,
    /// Access granted to the member.
    pub access: VaultAccess,
    /// Whether the member acknowledged the grant.
    pub granted: bool,
}

/// Failure while creating or granting vault access.
#[derive(Debug, Error, uniffi::Error)]
pub enum VaultError {
    #[error("vault name must contain between 1 and 128 characters")]
    InvalidName,
    #[error("unknown vault {vault_id}")]
    UnknownVault { vault_id: String },
    #[error("unknown paired device {endpoint_id}")]
    UnknownDevice { endpoint_id: String },
    #[error("invalid endpoint ID: {reason}")]
    InvalidEndpointId { reason: String },
    #[error("vault replication failed: {reason}")]
    Replication { reason: String },
    #[error("vault storage failed: {reason}")]
    Storage { reason: String },
    #[error("vault key distribution failed: {reason}")]
    Distribution { reason: String },
    #[error("vault secret storage failed: {reason}")]
    Secret { reason: String },
    #[error("invalid vault path: {reason}")]
    InvalidPath { reason: String },
    #[error("vault path is already used by another vault: {path}")]
    PathInUse { path: String },
}

/// Resolves vaults to their local directories on this device.
///
/// The binding is purely local: it is stored per device and never replicated.
#[uniffi::export]
pub trait VaultResolver: Send + Sync + Debug {
    /// Returns the local directory bound to `vault_id`.
    ///
    /// Returns `Ok(None)` for a known vault that has not been placed on this
    /// device yet.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::UnknownVault`] for an unknown vault or
    /// [`VaultError::Storage`] when persisted locations cannot be read.
    fn resolve(&self, vault_id: String) -> Result<Option<PathBuf>, VaultError>;

    /// Binds `vault_id` to an existing local directory.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::UnknownVault`] for an unknown vault,
    /// [`VaultError::InvalidPath`] when `path` is not an existing writable
    /// directory, [`VaultError::PathInUse`] when another vault already uses it,
    /// or [`VaultError::Storage`] when the binding cannot be persisted.
    fn bind(&self, vault_id: String, path: PathBuf) -> Result<(), VaultError>;

    /// Removes the local directory binding for `vault_id`.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::Storage`] when the binding cannot be removed.
    fn unbind(&self, vault_id: String) -> Result<(), VaultError>;
}

/// Manages encrypted vaults and their device membership.
#[uniffi::export]
#[async_trait]
pub trait Vaults: Send + Sync + Debug {
    /// Creates a new encrypted vault owned by this device and binds it to the
    /// existing local directory `path`.
    async fn create(&self, name: String, path: PathBuf) -> Result<Vault, VaultError>;

    /// Lists vaults known to this device.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::Storage`] when persisted vault metadata cannot be read.
    fn list(&self) -> Result<Vec<Vault>, VaultError>;

    /// Lists members of a vault known to this device.
    ///
    /// # Errors
    ///
    /// Returns [`VaultError::UnknownVault`] for an unknown vault or
    /// [`VaultError::Storage`] when persisted membership cannot be read.
    fn members(&self, vault_id: String) -> Result<Vec<VaultMember>, VaultError>;

    /// Grants a paired device access to a vault and waits for acknowledgement.
    async fn grant(
        &self,
        vault_id: String,
        endpoint_id: String,
        access: VaultAccess,
    ) -> Result<VaultMember, VaultError>;
}
