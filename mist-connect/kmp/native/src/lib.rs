#![allow(clippy::missing_errors_doc)]
//! Native artifact for the Kotlin Multiplatform Mist SDK.
//!
//! The cdylib links the core runtime component and every optional extension
//! component so a single `libmist_kmp` library serves all generated Kotlin
//! packages. The re-exports keep each component's `UniFFI` scaffolding linked.

pub use mist_kmp_core::{
    MistDeviceEvents, MistDevices, MistKmpOptions, MistKmpRuntime, MistPairing,
    create_mist_kmp_runtime, spawn_on,
};
pub use mist_kmp_ext_blobs::{MistBlobs, attach_blobs};
pub use mist_kmp_ext_clipboard::{MistClipboard, MistClipboardEvents, attach_clipboard};
pub use mist_kmp_ext_files::{MistFileInbox, MistFileOffers, MistFiles, attach_files};
pub use mist_kmp_ext_media::{MistMedia, MistMediaEvents, attach_media};
pub use mist_kmp_ext_notifications::{
    MistNotificationActivations, MistNotificationConsumed, MistNotificationEvents,
    MistNotifications, attach_notifications,
};
pub use mist_kmp_ext_vaults::{MistVaultResolver, MistVaultServices, MistVaults, attach_vaults};
pub use mist_kmp_ext_zipline::{MistZipline, MistZiplineEvents, attach_zipline};

#[cfg(test)]
mod tests {
    use super::*;
    use mist_sdk::{AppConfig, DeviceClass, DeviceInfo, Platform};
    use std::path::Path;
    use std::sync::Arc;

    fn path(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    #[test]
    fn attaches_every_extension_to_a_local_runtime() {
        let dir = tempfile::TempDir::new().unwrap();
        let runtime = create_mist_kmp_runtime(
            AppConfig {
                app_id: "kmp-native-test".to_owned(),
                secret_namespace: "kmp-native-test".to_owned(),
                state_directory: path(&dir.path().join("mist")),
            },
            DeviceInfo {
                display_name: "kmp-test".to_owned(),
                device_class: DeviceClass::Desktop,
                platform: Platform::Linux,
            },
            MistKmpOptions {
                platform_secrets: false,
                local_only: true,
            },
            None,
        )
        .unwrap();
        let blobs = attach_blobs(Arc::clone(&runtime), path(&dir.path().join("blobs"))).unwrap();
        assert!(attach_blobs(Arc::clone(&runtime), path(&dir.path().join("blobs-2"))).is_err());
        let _notifications = attach_notifications(
            Arc::clone(&runtime),
            Arc::clone(&blobs),
            path(&dir.path().join("notifications")),
        )
        .unwrap();
        let _clipboard = attach_clipboard(
            Arc::clone(&runtime),
            Arc::clone(&blobs),
            path(&dir.path().join("clipboard")),
        )
        .unwrap();
        let _files = attach_files(Arc::clone(&runtime), Arc::clone(&blobs), None).unwrap();
        let _media = attach_media(
            Arc::clone(&runtime),
            Arc::clone(&blobs),
            path(&dir.path().join("media")),
            None,
        )
        .unwrap();
        let vaults =
            attach_vaults(Arc::clone(&runtime), blobs, path(&dir.path().join("docs"))).unwrap();
        let vault_service = vaults.vaults();
        assert!(vault_service.list().is_ok());
        let _resolver = vaults.resolver();
        let _zipline = attach_zipline(Arc::clone(&runtime)).unwrap();
        runtime.shutdown().unwrap();
    }
}
