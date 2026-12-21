//! Host-only runtime construction and platform integration.
//!
//! Applications use [`crate::runtime::MistRuntime`] after construction. This
//! module is intentionally the only public seam that knows about Iroh host
//! extensions or the on-disk state location.

use std::path::PathBuf;
use std::sync::Arc;

use iroh::address_lookup::AddressLookupBuilder;
use iroh::endpoint::transports::CustomTransport;
use mist_sdk::{AppConfig, DeviceInfo, Extension, SecretStore};
use thiserror::Error;

pub use crate::runtime::MistRuntime;
use crate::runtime::{MistBuilder, MistError};
use crate::storage::{SqliteStateStore, StateStore, StoredAddressLookup};

/// Failure while opening persisted state or binding the native runtime.
#[derive(Debug, Error)]
pub enum StartupError {
    /// Rust's binding executor could not run the construction task.
    #[error("failed to run the Mist native executor: {reason}")]
    Executor { reason: String },
    /// Persisted state could not be opened or validated.
    #[error("failed to open Mist state: {reason}")]
    Storage { reason: String },
    /// Iroh could not bind the local endpoint.
    #[error("failed to bind the Mist runtime: {reason}")]
    Bind { reason: String },
}

/// Host composition builder for a persistent Mist runtime.
///
/// Custom transports, address lookups, and extensions belong here because they
/// configure Iroh or the runtime before use.
#[derive(Debug)]
pub struct MistFactory {
    config: AppConfig,
    builder: MistBuilder,
    extensions: Vec<Arc<dyn Extension>>,
}

impl MistFactory {
    /// Opens `mist.sqlite3` below `config.state_directory` and prepares a
    /// runtime for the embedding application described by `config`. The stable
    /// local Iroh identity is loaded or created from the configured secret
    /// store when the runtime binds.
    ///
    /// # Errors
    ///
    /// Existing corrupt identity or database state fails startup rather than
    /// silently rotating the device identity.
    pub fn new(config: AppConfig, device_info: DeviceInfo) -> Result<Self, StartupError> {
        let state_directory = PathBuf::from(&config.state_directory);
        std::fs::create_dir_all(&state_directory).map_err(|error| StartupError::Storage {
            reason: format!(
                "failed to create state directory {}: {error}",
                state_directory.display()
            ),
        })?;
        let database_path = state_directory.join("mist.sqlite3");
        let store: Arc<dyn StateStore> =
            Arc::new(SqliteStateStore::open(&database_path).map_err(|error| {
                StartupError::Storage {
                    reason: error.to_string(),
                }
            })?);
        let lookup = StoredAddressLookup::new(Arc::clone(&store));
        Ok(Self {
            config: config.clone(),
            builder: MistBuilder::new(device_info)
                .app_id(config.app_id)
                .address_lookup(lookup)
                .state_store(store),
            extensions: Vec::new(),
        })
    }

    /// Adds a platform packet transport, such as Bluetooth.
    #[must_use]
    pub fn custom_transport(mut self, transport: Arc<dyn CustomTransport>) -> Self {
        self.builder = self.builder.custom_transport(transport);
        self
    }

    /// Adds an additional Iroh address lookup or publisher.
    #[must_use]
    pub fn address_lookup(mut self, lookup: impl AddressLookupBuilder) -> Self {
        self.builder = self.builder.address_lookup(lookup);
        self
    }

    /// Disables relay networking for isolated tests.
    #[must_use]
    pub fn local_only(mut self) -> Self {
        self.builder = self.builder.local_only();
        self
    }

    /// Uses the platform OS keystore for device and vault secrets under
    /// [`AppConfig::secret_namespace`], falling back to the `SQLite` secrets
    /// table when the OS store is unavailable.
    #[must_use]
    pub fn platform_secrets(mut self) -> Self {
        self.builder = self
            .builder
            .platform_secrets(self.config.secret_namespace.clone());
        self
    }

    /// Injects an explicit secret store instead of the platform or `SQLite`
    /// store. Intended for embedding applications and isolation tests.
    #[must_use]
    pub fn secrets(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.builder = self.builder.secrets(secrets);
        self
    }

    /// Wraps an embedder-supplied primary secret store (for example an Android
    /// Keystore callback) with the `SQLite` fallback store. Existing fallback
    /// entries are migrated into the primary store on read/write.
    #[must_use]
    pub fn secrets_with_fallback(mut self, primary: Arc<dyn SecretStore>) -> Self {
        self.builder = self.builder.secrets_with_fallback(primary);
        self
    }

    /// Registers an extension to attach once the runtime is bound.
    #[must_use]
    pub fn extension(mut self, extension: Arc<dyn Extension>) -> Self {
        self.extensions.push(extension);
        self
    }

    /// Binds the endpoint and attaches every registered extension.
    ///
    /// # Errors
    ///
    /// Returns an error if Iroh or persisted state cannot initialize.
    pub async fn create(self) -> Result<Arc<MistRuntime>, StartupError> {
        let runtime = self.builder.bind().await.map_err(startup_error)?;
        for extension in self.extensions {
            runtime
                .attach_extension(extension)
                .await
                .map_err(|error| StartupError::Bind {
                    reason: error.to_string(),
                })?;
        }
        Ok(runtime)
    }
}

fn startup_error(error: MistError) -> StartupError {
    match error {
        MistError::Bind(error) => StartupError::Bind {
            reason: error.to_string(),
        },
        MistError::Storage(error) => StartupError::Storage {
            reason: error.to_string(),
        },
        MistError::Secret(error) => StartupError::Storage {
            reason: error.to_string(),
        },
        MistError::Connect(_) | MistError::Accept(_) => StartupError::Bind {
            reason: error.to_string(),
        },
    }
}
