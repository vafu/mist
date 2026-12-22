use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use mist_bundle::{
    AppConfig, BundleOptions, DeviceInfo, Extension, ExtensionDescriptor, MistBundle,
    PluginSelection, StartupError,
};
use mist_sdk::{DeviceClass, Host, HostError, Platform};
use tempfile::TempDir;

#[derive(Debug)]
struct CustomExtension {
    id: &'static str,
    channels: Vec<String>,
    protocols: Vec<Vec<u8>>,
    attached: Arc<AtomicBool>,
    shut_down: Arc<AtomicBool>,
}

impl CustomExtension {
    fn new(id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            channels: Vec::new(),
            protocols: Vec::new(),
            attached: Arc::new(AtomicBool::new(false)),
            shut_down: Arc::new(AtomicBool::new(false)),
        })
    }

    fn with_channels(mut self: Arc<Self>, channels: Vec<&str>) -> Arc<Self> {
        Arc::get_mut(&mut self).unwrap().channels =
            channels.into_iter().map(ToOwned::to_owned).collect();
        self
    }

    fn with_protocols(mut self: Arc<Self>, protocols: Vec<&str>) -> Arc<Self> {
        Arc::get_mut(&mut self).unwrap().protocols = protocols
            .into_iter()
            .map(|protocol| protocol.as_bytes().to_vec())
            .collect();
        self
    }
}

#[async_trait]
impl Extension for CustomExtension {
    fn descriptor(&self) -> ExtensionDescriptor {
        ExtensionDescriptor {
            id: self.id.to_owned(),
            version: "1".to_owned(),
            channels: self.channels.clone(),
            protocols: self.protocols.clone(),
        }
    }

    async fn attach(&self, _host: Arc<dyn Host>) -> Result<(), HostError> {
        self.attached.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), HostError> {
        self.shut_down.store(true, Ordering::SeqCst);
        Ok(())
    }
}

fn device() -> DeviceInfo {
    DeviceInfo {
        display_name: "composition-test".to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

fn config(dir: &TempDir) -> AppConfig {
    AppConfig {
        app_id: "composition-test".to_owned(),
        secret_namespace: "composition-test".to_owned(),
        state_directory: dir.path().to_string_lossy().into_owned(),
    }
}

#[tokio::test]
async fn minimal_core_composes_no_extensions() {
    let dir = TempDir::new().unwrap();
    let bundle = MistBundle::create(
        config(&dir),
        device(),
        BundleOptions {
            local_only: true,
            ..BundleOptions::default()
        },
    )
    .await
    .unwrap();
    assert!(bundle.descriptors().is_empty());
    let services = bundle.services();
    assert!(services.blobs.is_none());
    assert!(services.notifications.is_none());
    assert!(services.clipboard.is_none());
    assert!(services.files.is_none());
    assert!(services.media.is_none());
    assert!(services.vaults.is_none());
    assert!(!bundle.runtime().endpoint_id().is_empty());
    bundle.runtime().shutdown().await.unwrap();
}

#[tokio::test]
async fn selective_subset_exposes_only_requested_services() {
    let dir = TempDir::new().unwrap();
    let options = BundleOptions {
        plugins: PluginSelection {
            blobs: true,
            files: true,
            ..PluginSelection::none()
        },
        files_inbox: Some(dir.path().join("inbox")),
        local_only: true,
        ..BundleOptions::default()
    };
    let bundle = MistBundle::create(config(&dir), device(), options)
        .await
        .unwrap();
    let ids: Vec<&str> = bundle
        .descriptors()
        .iter()
        .map(|descriptor| descriptor.id.as_str())
        .collect();
    assert_eq!(ids, ["blobs", "files"]);
    let services = bundle.services();
    assert!(services.blobs.is_some());
    assert!(services.files.is_some());
    assert!(services.notifications.is_none());
    assert!(services.clipboard.is_none());
    assert!(services.media.is_none());
    assert!(services.vaults.is_none());
    bundle.runtime().shutdown().await.unwrap();
}

#[tokio::test]
async fn dependent_plugin_auto_includes_blobs() {
    let dir = TempDir::new().unwrap();
    let options = BundleOptions {
        plugins: PluginSelection {
            notifications: true,
            ..PluginSelection::none()
        },
        local_only: true,
        ..BundleOptions::default()
    };
    let bundle = MistBundle::create(config(&dir), device(), options)
        .await
        .unwrap();
    let ids: Vec<&str> = bundle
        .descriptors()
        .iter()
        .map(|descriptor| descriptor.id.as_str())
        .collect();
    assert_eq!(ids, ["blobs", "notifications"]);
    assert!(bundle.services().blobs.is_some());
    assert!(bundle.services().notifications.is_some());
    bundle.runtime().shutdown().await.unwrap();
}

#[tokio::test]
async fn custom_extension_is_attached_and_shut_down() {
    let dir = TempDir::new().unwrap();
    let custom = CustomExtension::new("custom");
    let attached = Arc::clone(&custom.attached);
    let shut_down = Arc::clone(&custom.shut_down);
    let options = BundleOptions {
        local_only: true,
        custom_extensions: vec![custom],
        ..BundleOptions::default()
    };
    let bundle = MistBundle::create(config(&dir), device(), options)
        .await
        .unwrap();
    assert!(attached.load(Ordering::SeqCst));
    assert!(
        bundle
            .descriptors()
            .iter()
            .any(|descriptor| descriptor.id == "custom")
    );
    bundle.runtime().shutdown().await.unwrap();
    assert!(shut_down.load(Ordering::SeqCst));
}

#[tokio::test]
async fn duplicate_descriptors_are_rejected_before_binding() {
    let dir = TempDir::new().unwrap();
    let duplicate_id = CustomExtension::new("notifications");
    let error = MistBundle::create(
        config(&dir),
        device(),
        BundleOptions {
            plugins: PluginSelection {
                notifications: true,
                ..PluginSelection::none()
            },
            local_only: true,
            custom_extensions: vec![duplicate_id],
            ..BundleOptions::default()
        },
    )
    .await
    .unwrap_err();
    match error {
        StartupError::Extension { name, reason } => {
            assert_eq!(name, "notifications");
            assert!(
                reason.contains("duplicate extension id"),
                "reason: {reason}"
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let dir = TempDir::new().unwrap();
    let duplicate_channel = CustomExtension::new("other").with_channels(vec!["clipboard"]);
    let error = MistBundle::create(
        config(&dir),
        device(),
        BundleOptions {
            plugins: PluginSelection {
                clipboard: true,
                ..PluginSelection::none()
            },
            local_only: true,
            custom_extensions: vec![duplicate_channel],
            ..BundleOptions::default()
        },
    )
    .await
    .unwrap_err();
    match error {
        StartupError::Extension { name, reason } => {
            assert_eq!(name, "other");
            assert!(reason.contains("duplicate channel"), "reason: {reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }

    let dir = TempDir::new().unwrap();
    let error = MistBundle::create(
        config(&dir),
        device(),
        BundleOptions {
            local_only: true,
            custom_extensions: vec![
                CustomExtension::new("first").with_protocols(vec!["same-alpn"]),
                CustomExtension::new("second").with_protocols(vec!["same-alpn"]),
            ],
            ..BundleOptions::default()
        },
    )
    .await
    .unwrap_err();
    match error {
        StartupError::Extension { name, reason } => {
            assert_eq!(name, "second");
            assert!(reason.contains("duplicate protocol"), "reason: {reason}");
        }
        other => panic!("unexpected error: {other:?}"),
    }
}
