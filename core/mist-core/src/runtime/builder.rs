use std::sync::Arc;

use iroh::address_lookup::AddressLookupBuilder;
use iroh::endpoint::Builder;
use iroh::endpoint::presets;
use iroh::endpoint::transports::CustomTransport;
use iroh::{Endpoint, RelayMode, SecretKey};

use tokio::runtime::Handle;

use super::address_publisher::{LocalAddressPublisher, PublishedAddresses};
use super::{MistError, MistRuntime};
use crate::MIST_ALPN;
use crate::secrets::{
    DEVICE_IDENTITY_KEY, FallbackSecretStore, SqliteSecretStore, platform_secret_store,
};
use crate::storage::{SqliteStateStore, StateStore};
use mist_sdk::{DeviceInfo, SecretStore, SecretStoreError};

/// Configures the Iroh endpoint owned by a [`MistRuntime`].
///
/// The default configuration uses Iroh's production relay and address lookup
/// services. Custom transports and address lookups must be added before
/// calling [`bind`](Self::bind).
#[derive(Debug)]
pub struct MistBuilder {
    endpoint: Builder,
    app_id: String,
    device_info: DeviceInfo,
    store: Arc<dyn StateStore>,
    local_addresses: tokio::sync::watch::Receiver<Option<PublishedAddresses>>,
    secrets: Option<Arc<dyn SecretStore>>,
    platform_secrets: Option<String>,
    executor: Option<Handle>,
}

impl MistBuilder {
    /// Creates a production endpoint configuration accepting the Mist ALPN.
    #[must_use]
    pub fn new(device_info: DeviceInfo) -> Self {
        let (publisher, local_addresses) = LocalAddressPublisher::new();
        Self {
            endpoint: Endpoint::builder(presets::N0)
                .alpns(vec![MIST_ALPN.to_vec()])
                .address_lookup(publisher),
            app_id: String::new(),
            device_info,
            store: Arc::new(
                SqliteStateStore::in_memory().expect("in-memory SQLite initialization must work"),
            ),
            local_addresses,
            secrets: None,
            platform_secrets: None,
            executor: None,
        }
    }

    pub(crate) fn platform_secrets(mut self, service: impl Into<String>) -> Self {
        self.secrets = None;
        self.platform_secrets = Some(service.into());
        self
    }

    pub(crate) fn state_store(mut self, store: Arc<dyn StateStore>) -> Self {
        self.store = store;
        self
    }

    pub(crate) fn app_id(mut self, app_id: impl Into<String>) -> Self {
        self.app_id = app_id.into();
        self
    }

    pub(crate) fn secrets(mut self, secrets: Arc<dyn SecretStore>) -> Self {
        self.secrets = Some(secrets);
        self.platform_secrets = None;
        self
    }

    pub(crate) fn executor(mut self, handle: Handle) -> Self {
        self.executor = Some(handle);
        self
    }

    pub(crate) fn secrets_with_fallback(mut self, primary: Arc<dyn SecretStore>) -> Self {
        let fallback: Arc<dyn SecretStore> =
            Arc::new(SqliteSecretStore::new(Arc::clone(&self.store)));
        self.secrets = Some(Arc::new(FallbackSecretStore::new(primary, fallback)));
        self.platform_secrets = None;
        self
    }

    /// Disables relay transport while preserving configured address lookups.
    ///
    /// This is useful for local tests and fully platform-provided networking.
    #[must_use]
    pub fn local_only(mut self) -> Self {
        self.endpoint = self.endpoint.relay_mode(RelayMode::Disabled);
        self
    }

    /// Adds a platform-provided packet transport to the Iroh endpoint.
    #[must_use]
    pub fn custom_transport(mut self, transport: Arc<dyn CustomTransport>) -> Self {
        self.endpoint = self.endpoint.add_custom_transport(transport);
        self
    }

    /// Adds an address lookup or publication service to the Iroh endpoint.
    #[must_use]
    pub fn address_lookup(mut self, lookup: impl AddressLookupBuilder) -> Self {
        self.endpoint = self.endpoint.address_lookup(lookup);
        self
    }

    /// Binds the endpoint and constructs the runtime root.
    ///
    /// # Errors
    ///
    /// Returns [`MistError::Bind`] when Iroh cannot bind the configured
    /// endpoint.
    pub async fn bind(self) -> Result<Arc<MistRuntime>, MistError> {
        let executor = match (self.executor.clone(), Handle::try_current()) {
            (Some(handle), _) => {
                if Handle::try_current().is_err() {
                    return Err(MistError::Executor {
                        reason: "binding requires an active Tokio runtime context".to_owned(),
                    });
                }
                handle
            }
            (None, Ok(handle)) => handle,
            (None, Err(error)) => {
                return Err(MistError::Executor {
                    reason: format!("binding requires a Tokio runtime context: {error}"),
                });
            }
        };
        let fallback: Arc<dyn SecretStore> =
            Arc::new(SqliteSecretStore::new(Arc::clone(&self.store)));
        let secrets = if let Some(secrets) = self.secrets {
            secrets
        } else if let Some(service) = self.platform_secrets {
            platform_secret_store(fallback, &service)
        } else {
            fallback
        };
        let identity = load_or_generate_identity(&secrets, &self.store)?;
        let endpoint = self
            .endpoint
            .secret_key(identity)
            .alpns(vec![MIST_ALPN.to_vec()])
            .bind()
            .await?;
        MistRuntime::from_endpoint(
            endpoint,
            &self.app_id,
            &self.device_info,
            self.store,
            self.local_addresses,
            secrets,
            executor,
        )
        .map_err(MistError::from)
    }
}

/// Loads the local identity from the configured secret store, migrating a
/// legacy `SQLite` identity once and generating a new one only when neither
/// location holds one.
fn load_or_generate_identity(
    secrets: &Arc<dyn SecretStore>,
    store: &Arc<dyn StateStore>,
) -> Result<SecretKey, MistError> {
    if let Some(bytes) = secrets.get(DEVICE_IDENTITY_KEY.to_owned())? {
        let bytes: [u8; 32] =
            bytes
                .try_into()
                .map_err(|bytes: Vec<u8>| SecretStoreError::Corrupt {
                    reason: format!(
                        "stored device identity has {} bytes, expected 32",
                        bytes.len()
                    ),
                })?;
        // Drop any legacy plaintext copy once the secret store owns identity.
        let _ = store.delete_identity();
        return Ok(SecretKey::from_bytes(&bytes));
    }
    if let Some(identity) = store.load_identity()? {
        secrets.set(DEVICE_IDENTITY_KEY.to_owned(), identity.to_vec())?;
        let _ = store.delete_identity();
        return Ok(SecretKey::from_bytes(&identity));
    }
    if !store.load_devices()?.is_empty() {
        return Err(MistError::Secret(SecretStoreError::Failed {
            reason: "device identity is missing while state contains trusted devices".to_owned(),
        }));
    }
    let identity = SecretKey::generate().to_bytes();
    secrets.set(DEVICE_IDENTITY_KEY.to_owned(), identity.to_vec())?;
    Ok(SecretKey::from_bytes(&identity))
}
