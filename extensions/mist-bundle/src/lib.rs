//! Reusable composition bundle for Mist embedding applications.
//!
//! The bundle owns the boilerplate of building the selected `mist-ext-*`
//! extensions for a state directory, attaching them to a [`MistFactory`], and
//! returning the service handles held by the embedding app. The runtime keeps
//! ownership of every attached extension; consumers keep only service trait
//! objects.

use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

pub use mist::{MistFactory, MistRuntime};
pub use mist_sdk::{
    AppConfig, DeviceInfo, Extension, ExtensionDescriptor, SecretStore, ShutdownError, StartupError,
};

use mist_ext_blobs::{BlobService, BlobsExtension};
use mist_ext_clipboard::{Clipboard, ClipboardExtension};
use mist_ext_files::{FileTransfer, FilesExtension};
use mist_ext_media::{Media, MediaCommandHandler, MediaExtension, MediaProvider};
use mist_ext_notifications::{NotificationChannel, NotificationsExtension};
use mist_ext_vault::{VaultExtension, VaultResolver, Vaults};

/// Selected plugins for one bundle composition.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct PluginSelection {
    pub blobs: bool,
    pub notifications: bool,
    pub clipboard: bool,
    pub files: bool,
    pub media: bool,
    pub vaults: bool,
}

impl PluginSelection {
    /// No feature plugins (minimal core runtime).
    #[must_use]
    pub const fn none() -> Self {
        Self {
            blobs: false,
            notifications: false,
            clipboard: false,
            files: false,
            media: false,
            vaults: false,
        }
    }

    /// Every built-in extension.
    #[must_use]
    pub const fn all() -> Self {
        Self {
            blobs: true,
            notifications: true,
            clipboard: true,
            files: true,
            media: true,
            vaults: true,
        }
    }

    fn requires_blobs(self) -> bool {
        self.notifications || self.clipboard || self.files || self.media || self.vaults
    }

    fn effective(self) -> Self {
        Self {
            blobs: self.blobs || self.requires_blobs(),
            ..self
        }
    }
}

/// Options for [`MistBundle::create`].
pub struct BundleOptions {
    /// Plugin subset to compose. Dependent features automatically include blobs.
    pub plugins: PluginSelection,
    /// Optional inbox directory for incoming files (`None` accepts offers
    /// without auto-exporting into a directory).
    pub files_inbox: Option<PathBuf>,
    /// Optional platform media backend attached to the media extension.
    pub media_provider: Option<Arc<dyn MediaProvider>>,
    /// Optional callback for media commands addressed to local players.
    pub media_command_handler: Option<Arc<dyn MediaCommandHandler>>,
    /// Use the platform OS secret store under `AppConfig.secret_namespace`
    /// (with `SQLite` fallback).
    pub platform_secrets: bool,
    /// Optional embedder-supplied primary secret store, wrapped with the `SQLite`
    /// fallback (takes precedence over `platform_secrets`).
    pub secret_store: Option<Arc<dyn SecretStore>>,
    /// Disable relay networking (useful for local tests).
    pub local_only: bool,
    /// Additional embedder-supplied extensions attached after the built-ins.
    pub custom_extensions: Vec<Arc<dyn Extension>>,
}

impl Default for BundleOptions {
    fn default() -> Self {
        Self {
            plugins: PluginSelection::none(),
            files_inbox: None,
            media_provider: None,
            media_command_handler: None,
            platform_secrets: false,
            secret_store: None,
            local_only: false,
            custom_extensions: Vec::new(),
        }
    }
}

impl fmt::Debug for BundleOptions {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("BundleOptions")
            .field("plugins", &self.plugins)
            .field("files_inbox", &self.files_inbox)
            .field("media_provider", &self.media_provider.is_some())
            .field(
                "media_command_handler",
                &self.media_command_handler.is_some(),
            )
            .field("platform_secrets", &self.platform_secrets)
            .field("secret_store", &self.secret_store.is_some())
            .field("local_only", &self.local_only)
            .field("custom_extensions", &self.custom_extensions.len())
            .finish()
    }
}

impl BundleOptions {
    /// Options selecting every built-in extension with default directories and
    /// no platform hooks.
    #[must_use]
    pub fn full() -> Self {
        Self {
            plugins: PluginSelection::all(),
            ..Self::default()
        }
    }
}

/// Service handles exposed by the selected extensions.
#[derive(Clone, Default)]
pub struct Services {
    pub blobs: Option<Arc<dyn BlobService>>,
    pub notifications: Option<Arc<dyn NotificationChannel>>,
    pub clipboard: Option<Arc<dyn Clipboard>>,
    pub media: Option<Arc<dyn Media>>,
    pub files: Option<Arc<dyn FileTransfer>>,
    pub vaults: Option<Arc<dyn Vaults>>,
    pub vault_resolver: Option<Arc<dyn VaultResolver>>,
}

impl fmt::Debug for Services {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Services")
            .field("blobs", &self.blobs.is_some())
            .field("notifications", &self.notifications.is_some())
            .field("clipboard", &self.clipboard.is_some())
            .field("media", &self.media.is_some())
            .field("files", &self.files.is_some())
            .field("vaults", &self.vaults.is_some())
            .field("vault_resolver", &self.vault_resolver.is_some())
            .finish()
    }
}

/// Running runtime plus the service handles of its selected extensions.
#[derive(Debug)]
pub struct MistBundle {
    runtime: Arc<MistRuntime>,
    services: Services,
    descriptors: Vec<ExtensionDescriptor>,
}

impl MistBundle {
    /// Builds the factory, composes and attaches the selected extensions, and
    /// binds the runtime.
    ///
    /// # Errors
    ///
    /// Returns a [`StartupError`] when state, secrets, endpoint binding, or an
    /// extension fails to initialize.
    pub async fn create(
        config: AppConfig,
        device_info: DeviceInfo,
        options: BundleOptions,
    ) -> Result<Self, StartupError> {
        let state_directory = PathBuf::from(&config.state_directory);
        let mut factory = MistFactory::new(config, device_info)?;
        if options.local_only {
            factory = factory.local_only();
        }
        if let Some(secret_store) = options.secret_store.clone() {
            factory = factory.secrets_with_fallback(secret_store);
        } else if options.platform_secrets {
            factory = factory.platform_secrets();
        }

        let plugins = options.plugins.effective();
        let mut services = Services::default();
        let mut descriptors = Vec::new();
        let mut blobs: Option<Arc<dyn BlobService>> = None;

        if plugins.blobs {
            let extension = BlobsExtension::new(state_directory.join("blobs"));
            register_descriptor(&mut descriptors, extension.descriptor())?;
            blobs = Some(extension.service());
            services.blobs = blobs.clone();
            factory = factory.extension(extension);
        }

        if plugins.notifications {
            let extension = NotificationsExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("notifications"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.notifications = Some(extension.channel());
            factory = factory.extension(extension);
        }

        if plugins.clipboard {
            let extension = ClipboardExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("clipboard"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.clipboard = Some(extension.clipboard());
            factory = factory.extension(extension);
        }

        if plugins.files {
            let extension =
                FilesExtension::new(required_blobs(blobs.as_ref())?, options.files_inbox.clone());
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.files = Some(extension.files());
            factory = factory.extension(extension);
        }

        if plugins.media {
            let extension = MediaExtension::new(required_blobs(blobs.as_ref())?);
            register_descriptor(&mut descriptors, extension.descriptor())?;
            if let Some(provider) = options.media_provider.as_ref() {
                extension.attach_media(provider);
            }
            if let Some(handler) = options.media_command_handler.as_ref() {
                extension.set_media_command_handler(Arc::clone(handler));
            }
            services.media = Some(extension.media());
            factory = factory.extension(extension);
        }

        if plugins.vaults {
            let extension = VaultExtension::new(
                required_blobs(blobs.as_ref())?,
                state_directory.join("docs"),
            );
            register_descriptor(&mut descriptors, extension.descriptor())?;
            services.vaults = Some(extension.vaults());
            services.vault_resolver = Some(extension.resolver());
            factory = factory.extension(extension);
        }

        for extension in options.custom_extensions {
            register_descriptor(&mut descriptors, extension.descriptor())?;
            factory = factory.extension(extension);
        }

        let runtime = factory.create().await?;
        Ok(Self {
            runtime,
            services,
            descriptors,
        })
    }

    /// Returns the running runtime.
    #[must_use]
    pub fn runtime(&self) -> &Arc<MistRuntime> {
        &self.runtime
    }

    /// Returns the selected service handles.
    #[must_use]
    pub fn services(&self) -> &Services {
        &self.services
    }

    /// Returns the descriptors of the composed extensions in attach order.
    #[must_use]
    pub fn descriptors(&self) -> &[ExtensionDescriptor] {
        &self.descriptors
    }

    /// Consumes the bundle into the runtime and service handles.
    #[must_use]
    pub fn into_parts(self) -> (Arc<MistRuntime>, Services) {
        (self.runtime, self.services)
    }
}

fn required_blobs(
    blobs: Option<&Arc<dyn BlobService>>,
) -> Result<Arc<dyn BlobService>, StartupError> {
    blobs.cloned().ok_or_else(|| StartupError::Extension {
        name: "blobs".to_owned(),
        reason: "blob service is required by the selected plugins".to_owned(),
    })
}

fn register_descriptor(
    descriptors: &mut Vec<ExtensionDescriptor>,
    descriptor: ExtensionDescriptor,
) -> Result<(), StartupError> {
    if descriptor.id.trim().is_empty() {
        return Err(StartupError::Extension {
            name: descriptor.id,
            reason: "extension id must not be empty".to_owned(),
        });
    }
    if descriptors
        .iter()
        .any(|existing| existing.id == descriptor.id)
    {
        return Err(StartupError::Extension {
            name: descriptor.id,
            reason: "duplicate extension id".to_owned(),
        });
    }
    for channel in &descriptor.channels {
        if descriptors
            .iter()
            .any(|existing| existing.channels.contains(channel))
        {
            return Err(StartupError::Extension {
                name: descriptor.id,
                reason: format!("duplicate channel {channel:?}"),
            });
        }
    }
    for protocol in &descriptor.protocols {
        if descriptors
            .iter()
            .any(|existing| existing.protocols.contains(protocol))
        {
            return Err(StartupError::Extension {
                name: descriptor.id,
                reason: format!("duplicate protocol {protocol:?}"),
            });
        }
    }
    descriptors.push(descriptor);
    Ok(())
}
