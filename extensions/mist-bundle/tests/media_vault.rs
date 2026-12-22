use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use mist_bundle::{AppConfig, BundleOptions, DeviceInfo, MistBundle, PluginSelection};
use mist_ext_media::{
    LocalPlayer, MediaCommand, MediaProvider, MediaProviderError, MediaWatch, MediaWatchControl,
    MediaWatcher, PlaybackStatus,
};
use mist_ext_vault::VaultError;
use mist_sdk::{DeviceClass, Platform};
use tempfile::TempDir;

#[derive(Debug)]
enum WatcherEvent {
    Players(Vec<LocalPlayer>),
    Stop,
}

#[derive(Debug)]
struct FakeWatcher {
    rx: std::sync::mpsc::Receiver<WatcherEvent>,
}

impl MediaWatcher for FakeWatcher {
    fn next(&mut self) -> Result<Option<Vec<LocalPlayer>>, MediaProviderError> {
        match self.rx.recv() {
            Ok(WatcherEvent::Players(players)) => Ok(Some(players)),
            Ok(WatcherEvent::Stop) | Err(_) => Ok(None),
        }
    }
}

struct FakeControl {
    tx: std::sync::mpsc::Sender<WatcherEvent>,
    stop_called: Arc<AtomicBool>,
}

impl fmt::Debug for FakeControl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeControl").finish()
    }
}

impl MediaWatchControl for FakeControl {
    fn stop(&self) {
        self.stop_called.store(true, Ordering::SeqCst);
        let _ = self.tx.send(WatcherEvent::Stop);
    }
}

struct FakeProvider {
    watch_called: Arc<AtomicBool>,
    stop_called: Arc<AtomicBool>,
    rx: Mutex<Option<std::sync::mpsc::Receiver<WatcherEvent>>>,
    tx: std::sync::mpsc::Sender<WatcherEvent>,
}

impl fmt::Debug for FakeProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FakeProvider").finish()
    }
}

impl FakeProvider {
    fn new() -> Arc<Self> {
        let (tx, rx) = std::sync::mpsc::channel();
        Arc::new(Self {
            watch_called: Arc::new(AtomicBool::new(false)),
            stop_called: Arc::new(AtomicBool::new(false)),
            rx: Mutex::new(Some(rx)),
            tx,
        })
    }

    fn sample_player() -> LocalPlayer {
        LocalPlayer {
            id: "p1".to_owned(),
            name: "Player One".to_owned(),
            status: PlaybackStatus::Playing,
            metadata: mist_ext_media::MediaMetadata {
                title: "Track".to_owned(),
                artist: "Artist".to_owned(),
                album: "Album".to_owned(),
                art_url: String::new(),
                artwork: None,
                duration_ms: None,
            },
            commands: vec![MediaCommand::Play],
            position_ms: None,
        }
    }
}

#[async_trait]
impl MediaProvider for FakeProvider {
    fn watch(&self) -> Result<MediaWatch, MediaProviderError> {
        self.watch_called.store(true, Ordering::SeqCst);
        let rx = self
            .rx
            .lock()
            .unwrap()
            .take()
            .ok_or_else(|| MediaProviderError::Unavailable {
                reason: "watch already called".to_owned(),
            })?;
        let _ = self
            .tx
            .send(WatcherEvent::Players(vec![Self::sample_player()]));
        Ok(MediaWatch {
            watcher: Box::new(FakeWatcher { rx }),
            control: Arc::new(FakeControl {
                tx: self.tx.clone(),
                stop_called: Arc::clone(&self.stop_called),
            }),
        })
    }

    async fn command(
        &self,
        _player_id: &str,
        _command: MediaCommand,
    ) -> Result<(), MediaProviderError> {
        Ok(())
    }
}

fn device() -> DeviceInfo {
    DeviceInfo {
        display_name: "bundle-test".to_owned(),
        device_class: DeviceClass::Desktop,
        platform: Platform::Linux,
    }
}

fn config(directory: &TempDir) -> AppConfig {
    AppConfig {
        app_id: "bundle-test".to_owned(),
        secret_namespace: "bundle-test".to_owned(),
        state_directory: directory.path().to_string_lossy().into_owned(),
    }
}

#[tokio::test]
async fn media_watcher_starts_after_attach_and_stops_on_shutdown() {
    let dir = TempDir::new().unwrap();
    let provider = FakeProvider::new();
    assert!(!provider.watch_called.load(Ordering::SeqCst));
    let provider_dyn: Arc<dyn MediaProvider> = provider.clone();
    let options = BundleOptions {
        plugins: PluginSelection {
            media: true,
            ..PluginSelection::none()
        },
        media_provider: Some(provider_dyn),
        local_only: true,
        ..BundleOptions::default()
    };
    let bundle = MistBundle::create(config(&dir), device(), options)
        .await
        .unwrap();
    assert!(provider.watch_called.load(Ordering::SeqCst));
    let media = bundle.services().media.clone().unwrap();
    let mut found = false;
    for _ in 0..100 {
        if media.list().iter().any(|player| player.id == "p1") {
            found = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(found, "initial media snapshot was not published");
    bundle.runtime().shutdown().await.unwrap();
    assert!(provider.stop_called.load(Ordering::SeqCst));
}

#[tokio::test]
async fn vault_create_rolls_back_when_location_binding_fails() {
    let dir = TempDir::new().unwrap();
    let vault_dir = TempDir::new().unwrap();
    let options = BundleOptions {
        plugins: PluginSelection {
            vaults: true,
            ..PluginSelection::none()
        },
        local_only: true,
        ..BundleOptions::default()
    };
    let bundle = MistBundle::create(config(&dir), device(), options)
        .await
        .unwrap();
    let vaults = bundle.services().vaults.clone().unwrap();
    let path = vault_dir.path().to_string_lossy().into_owned();
    let created = vaults.create("one".to_owned(), path.clone()).await.unwrap();
    let error = vaults.create("two".to_owned(), path).await.unwrap_err();
    assert!(
        matches!(error, VaultError::PathInUse { .. }),
        "unexpected: {error:?}"
    );
    assert_eq!(vaults.list().unwrap().len(), 1);
    let stored = bundle
        .runtime()
        .host()
        .kv_list("vault".to_owned(), "vault:".to_owned())
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert!(
        vaults
            .list()
            .unwrap()
            .iter()
            .any(|vault| vault.vault_id == created.vault_id)
    );
    bundle.runtime().shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_vault_grant_removes_pending_member_row() {
    let dir_a = TempDir::new().unwrap();
    let dir_b = TempDir::new().unwrap();
    let vault_dir = TempDir::new().unwrap();
    let options_a = BundleOptions {
        plugins: PluginSelection {
            vaults: true,
            ..PluginSelection::none()
        },
        local_only: true,
        ..BundleOptions::default()
    };
    let bundle_a = MistBundle::create(config(&dir_a), device(), options_a)
        .await
        .unwrap();
    let bundle_b = MistBundle::create(
        config(&dir_b),
        device(),
        BundleOptions {
            local_only: true,
            ..BundleOptions::default()
        },
    )
    .await
    .unwrap();
    let offer = bundle_a.runtime().pairing().initiate().unwrap();
    let waiting = {
        let pairing = bundle_a.runtime().pairing();
        tokio::spawn(async move { pairing.wait_for_peer().await })
    };
    bundle_b.runtime().pairing().accept(offer).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let vaults = bundle_a.services().vaults.clone().unwrap();
    let vault = vaults
        .create(
            "one".to_owned(),
            vault_dir.path().to_string_lossy().into_owned(),
        )
        .await
        .unwrap();
    let peer_id = bundle_b.runtime().endpoint_id();
    let error = vaults
        .grant(
            vault.vault_id.clone(),
            peer_id.clone(),
            mist_ext_vault::VaultAccess::Read,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, VaultError::Distribution { .. }),
        "unexpected: {error:?}"
    );
    let rows = bundle_a
        .runtime()
        .host()
        .kv_list(
            "vault".to_owned(),
            format!("member:{}:{peer_id}", vault.vault_id),
        )
        .unwrap();
    assert!(rows.is_empty(), "pending member row was not rolled back");
    bundle_a.runtime().shutdown().await.unwrap();
    bundle_b.runtime().shutdown().await.unwrap();
}

#[tokio::test]
async fn blob_export_unique_avoids_overwriting_inbox_files() {
    let dir = TempDir::new().unwrap();
    let source_dir = TempDir::new().unwrap();
    let output_dir = TempDir::new().unwrap();
    let options = BundleOptions {
        plugins: PluginSelection {
            blobs: true,
            ..PluginSelection::none()
        },
        local_only: true,
        ..BundleOptions::default()
    };
    let bundle = MistBundle::create(config(&dir), device(), options)
        .await
        .unwrap();
    let blobs = bundle.services().blobs.clone().unwrap();
    let source = source_dir.path().join("example.txt");
    std::fs::write(&source, b"payload").unwrap();
    let blob = blobs.import_file(PathBuf::from(&source)).await.unwrap();
    assert_eq!(blobs.blob_size(&blob.hash).await.unwrap(), 7);
    let first = blobs
        .export_unique(&blob.hash, output_dir.path().to_path_buf(), "example.txt")
        .await
        .unwrap();
    let second = blobs
        .export_unique(&blob.hash, output_dir.path().to_path_buf(), "example.txt")
        .await
        .unwrap();
    assert_ne!(first, second);
    assert_eq!(std::fs::read(&first).unwrap(), b"payload");
    assert_eq!(std::fs::read(&second).unwrap(), b"payload");
    bundle.runtime().shutdown().await.unwrap();
}
