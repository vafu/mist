//! `UniFFI` facade composing the Mist runtime with its default extensions.
//!
//! FFI consumers can select the built-in extension subset and configure hooks
//! through [`MistConnectOptions`] plus the optional media-handler and
//! secret-store arguments. Arbitrary custom extensions are a Rust-only facade /
//! bundle feature (`MistFactory::extension`, `BundleOptions::custom_extensions`);
//! they are not exposed as `UniFFI` callbacks.

use std::path::PathBuf;
use std::sync::Arc;

use mist::{MistRuntime, ShutdownError, StartupError};
use mist_bundle::{BundleOptions, MistBundle, PluginSelection, Services};
use mist_ext_clipboard::Clipboard;
use mist_ext_files::FileTransfer;
use mist_ext_media::{Media, MediaCommandHandler};
use mist_ext_notifications::NotificationChannel;
use mist_ext_vault::{VaultResolver, Vaults};
use mist_sdk::{AppConfig, DeviceInfo, DeviceManager, Pairing, SecretStore};

/// Built-in extension selectable when composing an FFI runtime.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Plugin {
    Blobs,
    Notifications,
    Clipboard,
    Files,
    Media,
    Vaults,
}

/// Composition options for [`create_mist_connect_with_options`].
///
/// An empty `plugins` list composes the minimal core runtime (endpoint,
/// devices, pairing, channels) without feature extensions.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Default)]
pub struct MistConnectOptions {
    pub plugins: Vec<Plugin>,
    /// Optional directory for accepted incoming files.
    pub files_inbox: Option<String>,
    /// Use the platform OS keystore under `AppConfig.secret_namespace`.
    pub platform_secrets: bool,
}

impl MistConnectOptions {
    fn into_bundle_options(self) -> BundleOptions {
        let mut selection = PluginSelection::none();
        for plugin in self.plugins {
            match plugin {
                Plugin::Blobs => selection.blobs = true,
                Plugin::Notifications => selection.notifications = true,
                Plugin::Clipboard => selection.clipboard = true,
                Plugin::Files => selection.files = true,
                Plugin::Media => selection.media = true,
                Plugin::Vaults => selection.vaults = true,
            }
        }
        BundleOptions {
            plugins: selection,
            files_inbox: self.files_inbox.map(PathBuf::from),
            platform_secrets: self.platform_secrets,
            ..BundleOptions::default()
        }
    }
}

fn all_plugins() -> Vec<Plugin> {
    vec![
        Plugin::Blobs,
        Plugin::Notifications,
        Plugin::Clipboard,
        Plugin::Files,
        Plugin::Media,
        Plugin::Vaults,
    ]
}

fn full_options() -> BundleOptions {
    BundleOptions::full()
}

/// Composed Mist runtime with every default extension attached.
#[cfg_attr(feature = "ffi", derive(uniffi::Object))]
pub struct MistConnect {
    runtime: Arc<MistRuntime>,
    services: Services,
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

    /// Returns the notification channel when the notifications plugin is attached.
    #[must_use]
    pub fn notification_channel(&self) -> Option<Arc<dyn NotificationChannel>> {
        self.services.notifications.clone()
    }

    /// Returns the clipboard service when the clipboard plugin is attached.
    #[must_use]
    pub fn clipboard(&self) -> Option<Arc<dyn Clipboard>> {
        self.services.clipboard.clone()
    }

    /// Returns the media player service when the media plugin is attached.
    #[must_use]
    pub fn media(&self) -> Option<Arc<dyn Media>> {
        self.services.media.clone()
    }

    /// Returns the file transfer service when the files plugin is attached.
    #[must_use]
    pub fn files(&self) -> Option<Arc<dyn FileTransfer>> {
        self.services.files.clone()
    }

    /// Returns the encrypted vault service when the vault plugin is attached.
    #[must_use]
    pub fn vaults(&self) -> Option<Arc<dyn Vaults>> {
        self.services.vaults.clone()
    }

    /// Returns the local vault directory resolver when the vault plugin is attached.
    #[must_use]
    pub fn vault_resolver(&self) -> Option<Arc<dyn VaultResolver>> {
        self.services.vault_resolver.clone()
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

/// Creates the default composed runtime with every built-in extension.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize, or an extension fails to attach.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect(
    config: AppConfig,
    device_info: DeviceInfo,
) -> Result<Arc<MistConnect>, StartupError> {
    compose(config, device_info, full_options()).await
}

/// Creates the minimal core runtime without feature extensions.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_minimal(
    config: AppConfig,
    device_info: DeviceInfo,
) -> Result<Arc<MistConnect>, StartupError> {
    compose(config, device_info, BundleOptions::default()).await
}

/// Creates a runtime with a selected plugin subset and optional hooks.
///
/// `media_handler` attaches a callback for media commands addressed to local
/// players; `secret_store` injects a primary store (for example Android
/// Keystore) wrapped with the `SQLite` fallback.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize, or an extension fails to attach.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_options(
    config: AppConfig,
    device_info: DeviceInfo,
    options: MistConnectOptions,
    media_handler: Option<Box<dyn MediaCommandHandler>>,
    secret_store: Option<Box<dyn SecretStore>>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut bundle_options = options.into_bundle_options();
    bundle_options.media_command_handler = media_handler.map(Arc::from);
    bundle_options.secret_store = secret_store.map(Arc::from);
    compose(config, device_info, bundle_options).await
}

/// Creates the composed runtime with a media command handler and an
/// embedder-supplied primary secret store (for example Android Keystore),
/// falling back to the `SQLite` secrets table.
///
/// Prefer [`create_mist_connect_with_options`] for new integrations.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize, or an extension fails to attach.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_media_and_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = full_options();
    options.media_command_handler = Some(Arc::from(handler));
    options.secret_store = Some(Arc::from(secret_store));
    compose(config, device_info, options).await
}

/// Creates the composed runtime with an embedder-supplied primary secret
/// store (for example Android Keystore), falling back to `SQLite`.
///
/// Prefer [`create_mist_connect_with_options`] for new integrations.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize, or an extension fails to attach.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_secrets(
    config: AppConfig,
    device_info: DeviceInfo,
    secret_store: Box<dyn SecretStore>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = full_options();
    options.secret_store = Some(Arc::from(secret_store));
    compose(config, device_info, options).await
}

/// Creates the composed runtime with a media command handler attached.
///
/// Prefer [`create_mist_connect_with_options`] for new integrations.
///
/// # Errors
///
/// Returns an error when persistent state, secrets, or the Iroh endpoint cannot
/// initialize, or an extension fails to attach.
#[cfg_attr(feature = "ffi", uniffi::export(async_runtime = "tokio"))]
pub async fn create_mist_connect_with_media(
    config: AppConfig,
    device_info: DeviceInfo,
    handler: Box<dyn MediaCommandHandler>,
) -> Result<Arc<MistConnect>, StartupError> {
    let mut options = full_options();
    options.media_command_handler = Some(Arc::from(handler));
    compose(config, device_info, options).await
}

/// Returns the full plugin set for convenience in bindings.
#[must_use]
#[cfg_attr(feature = "ffi", uniffi::export)]
pub fn default_plugins() -> Vec<Plugin> {
    all_plugins()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_plugins_cover_every_builtin() {
        let plugins = default_plugins();
        assert_eq!(plugins.len(), 6);
        assert!(plugins.contains(&Plugin::Blobs));
        assert!(plugins.contains(&Plugin::Vaults));
    }

    #[test]
    fn options_map_to_bundle_selection_and_inbox() {
        let options = MistConnectOptions {
            plugins: vec![Plugin::Files],
            files_inbox: Some("/tmp/inbox".to_owned()),
            platform_secrets: true,
        };
        let bundle = options.into_bundle_options();
        assert!(bundle.plugins.files);
        assert!(!bundle.plugins.vaults);
        assert_eq!(bundle.files_inbox, Some(PathBuf::from("/tmp/inbox")));
        assert!(bundle.platform_secrets);
        // `files` requires blobs; bundle enables the dependency during create.
        assert!(!bundle.plugins.blobs);
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
