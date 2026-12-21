//! `UniFFI` facade composing the Mist runtime with its default extensions.

use std::sync::Arc;

use mist::{MistRuntime, ShutdownError, StartupError};
use mist_bundle::{BundleOptions, MistBundle, Services};
use mist_ext_clipboard::Clipboard;
use mist_ext_files::FileTransfer;
use mist_ext_media::{Media, MediaCommandHandler};
use mist_ext_notifications::NotificationChannel;
use mist_ext_vault::{VaultResolver, Vaults};
use mist_sdk::{AppConfig, DeviceInfo, DeviceManager, Pairing, SecretStore};

/// Composed Mist runtime with every default extension attached.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistConnect {
    runtime: Arc<MistRuntime>,
    services: Services,
}

fn required<T: ?Sized>(service: Option<Arc<T>>, name: &str) -> Arc<T> {
    service.unwrap_or_else(|| panic!("default Mist bundle is missing service {name}"))
}

impl std::fmt::Debug for MistConnect {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MistConnect")
            .field("endpoint_id", &self.runtime.endpoint_id())
            .finish_non_exhaustive()
    }
}

#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
impl MistConnect {
    /// Returns the stable local Iroh endpoint identity.
    #[must_use]
    pub fn endpoint_id(&self) -> String {
        self.runtime.endpoint_id()
    }

    /// Returns the paired-device management service.
    #[must_use]
    pub fn device_manager(&self) -> Arc<dyn DeviceManager> {
        self.runtime.device_manager()
    }

    /// Returns the pairing service.
    #[must_use]
    pub fn pairing(&self) -> Arc<dyn Pairing> {
        self.runtime.pairing()
    }

    /// Returns the notification channel.
    #[must_use]
    pub fn notification_channel(&self) -> Arc<dyn NotificationChannel> {
        required(self.services.notifications.clone(), "notifications")
    }

    /// Returns the clipboard service.
    #[must_use]
    pub fn clipboard(&self) -> Arc<dyn Clipboard> {
        required(self.services.clipboard.clone(), "clipboard")
    }

    /// Returns the media player service.
    #[must_use]
    pub fn media(&self) -> Arc<dyn Media> {
        required(self.services.media.clone(), "media")
    }

    /// Returns the file transfer service.
    #[must_use]
    pub fn files(&self) -> Arc<dyn FileTransfer> {
        required(self.services.files.clone(), "files")
    }

    /// Returns the encrypted vault service.
    #[must_use]
    pub fn vaults(&self) -> Arc<dyn Vaults> {
        required(self.services.vaults.clone(), "vaults")
    }

    /// Returns the local vault directory resolver.
    #[must_use]
    pub fn vault_resolver(&self) -> Arc<dyn VaultResolver> {
        required(self.services.vault_resolver.clone(), "vault_resolver")
    }

    /// Closes active sessions and the local endpoint.
    ///
    /// # Errors
    ///
    /// Returns an error when an attached extension fails to shut down.
    pub async fn shutdown(&self) -> Result<(), ShutdownError> {
        self.runtime.shutdown().await
    }
}

async fn compose(
    config: AppConfig,
    device_info: DeviceInfo,
    options: BundleOptions,
) -> Result<Arc<MistConnect>, StartupError> {
    let bundle = MistBundle::create(config, device_info, options).await?;
    let (runtime, services) = bundle.into_parts();
    Ok(Arc::new(MistConnect { runtime, services }))
}

/// Creates the default composed runtime.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect(
    config: AppConfig,
    device_info: DeviceInfo,
) -> Result<Arc<MistConnect>, StartupError> {
    compose(config, device_info, BundleOptions::full()).await
}

/// Creates the composed runtime with a media command handler and an
/// embedder-supplied primary secret store (for example Android Keystore),
/// falling back to the `SQLite` secrets table.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_media_and_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = BundleOptions::full();
    options.media_command_handler = Some(Arc::from(handler));
    options.secret_store = Some(Arc::from(secret_store));
    compose(config, device_info, options).await
}

/// Creates the composed runtime with an embedder-supplied primary secret
/// store (for example Android Keystore), falling back to `SQLite`.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = BundleOptions::full();
    options.secret_store = Some(Arc::from(secret_store));
    compose(config, device_info, options).await
}

/// Creates the composed runtime with a media command handler attached.
///
/// # Errors
///
/// Returns an error when the native executor, persistent state, or Iroh
/// endpoint cannot initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_media(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = BundleOptions::full();
    options.media_command_handler = Some(Arc::from(handler));
    compose(config, device_info, options).await
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
