#![allow(clippy::missing_errors_doc)]
#![allow(clippy::unused_self)]
//! Media control extension for Mist.
//!
//! Local players are published as snapshots over the `media` channel; remote
//! commands are routed back over the same channel.

use std::collections::HashMap;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use async_trait::async_trait;
use mist_ext_blobs::{BlobService, LeasedBlob};
use mist_sdk::{ChannelError, ChannelHandler, DeviceInfo, Extension, Host};
use prost::Message;
use thiserror::Error;
use tokio::sync::{Mutex as AsyncMutex, broadcast};

#[allow(clippy::all, clippy::pedantic)]
mod wire {
    include!(concat!(env!("OUT_DIR"), "/mist.v1.rs"));
}

/// Which device owns a media player.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaOrigin {
    Local,
    Remote,
}

/// Playback status reported by a media player.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlaybackStatus {
    Stopped,
    Playing,
    Paused,
}

/// Transport operations a player may accept.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaCommand {
    Play,
    Pause,
    PlayPause,
    Stop,
    Next,
    Previous,
}

/// Metadata describing the currently loaded media.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    pub artwork: Option<MediaArtwork>,
    pub duration_ms: Option<u64>,
}

/// Artwork attached to the currently loaded media.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaArtwork {
    pub mime_type: String,
    pub path: String,
}

/// Transport operations supported by a player.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaCapabilities {
    pub commands: Vec<MediaCommand>,
}

impl MediaCapabilities {
    #[must_use]
    pub fn supports(&self, command: MediaCommand) -> bool {
        self.commands.contains(&command)
    }
}

/// One controllable media player.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaPlayer {
    pub id: String,
    pub endpoint_id: String,
    pub name: String,
    pub device: DeviceInfo,
    pub origin: MediaOrigin,
    pub status: PlaybackStatus,
    pub metadata: MediaMetadata,
    pub artwork_path: Option<String>,
    pub capabilities: MediaCapabilities,
    pub position_ms: Option<u64>,
}

/// Kind of change to a media player.
#[cfg_attr(feature = "ffi", derive(uniffi::Enum))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaEventKind {
    Added,
    Changed,
    Removed,
}

/// Media player state change.
#[cfg_attr(feature = "ffi", derive(uniffi::Record))]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaEvent {
    pub kind: MediaEventKind,
    pub player: MediaPlayer,
}

/// Failure while controlling media players.
#[cfg_attr(feature = "ffi", derive(uniffi::Error))]
#[derive(Debug, Error)]
pub enum MediaError {
    #[error("unknown media player {player_id}")]
    UnknownPlayer { player_id: String },
    #[error("media transport failed: {reason}")]
    Transport { reason: String },
    #[error("the Mist media event stream is closed")]
    Closed,
    #[error("media subscriber missed {count} events")]
    Lagged { count: u64 },
    #[error("media executor failed: {reason}")]
    Executor { reason: String },
}

/// Event-driven stream of media player changes.
#[async_trait]
pub trait MediaEventStream: Send + Sync + Debug {
    async fn next(&self) -> Result<MediaEvent, MediaError>;
}

/// Platform callback for transport commands addressed to local players.
#[cfg_attr(feature = "ffi", uniffi::export(callback_interface))]
pub trait MediaCommandHandler: Send + Sync + Debug {
    fn command(&self, player_id: String, command: MediaCommand) -> Result<(), MediaError>;
}

/// Media players visible to this runtime, local and remote.
#[async_trait]
pub trait Media: Send + Sync + Debug {
    fn list(&self) -> Vec<MediaPlayer>;
    fn subscribe(&self) -> Arc<dyn MediaEventStream>;
    async fn command(&self, player_id: String, command: MediaCommand) -> Result<(), MediaError>;
    fn publish_local(&self, players: Vec<MediaPlayer>) -> Result<(), MediaError>;
}

/// Failure while talking to the platform media stack.
#[derive(Debug, thiserror::Error)]
pub enum MediaProviderError {
    #[error("media backend unavailable: {reason}")]
    Unavailable { reason: String },
    #[error("media backend rejected the command: {reason}")]
    Command { reason: String },
}

/// One player reported by a platform media backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalPlayer {
    pub id: String,
    pub name: String,
    pub status: PlaybackStatus,
    pub metadata: MediaMetadata,
    pub commands: Vec<MediaCommand>,
    pub position_ms: Option<u64>,
}

impl LocalPlayer {
    #[must_use]
    pub fn supports(&self, command: MediaCommand) -> bool {
        self.commands.contains(&command)
    }
}

/// Control handle for stopping a blocking media watcher.
pub trait MediaWatchControl: Send + Sync + Debug {
    fn stop(&self);
}

/// Watcher plus its cancellation control.
pub struct MediaWatch {
    pub watcher: Box<dyn MediaWatcher>,
    pub control: Arc<dyn MediaWatchControl>,
}

/// Platform media integration seam.
#[async_trait]
pub trait MediaProvider: Send + Sync + Debug {
    fn watch(&self) -> Result<MediaWatch, MediaProviderError>;
    async fn command(
        &self,
        player_id: &str,
        command: MediaCommand,
    ) -> Result<(), MediaProviderError>;
}

/// Blocking source of local player snapshots.
pub trait MediaWatcher: Send {
    fn next(&mut self) -> Result<Option<Vec<LocalPlayer>>, MediaProviderError>;
}

const CHANNEL: &str = "media";
const MAX_MEDIA_ID_LENGTH: usize = 256;
const MAX_MEDIA_NAME_LENGTH: usize = 256;
const MAX_MEDIA_TEXT_LENGTH: usize = 512;
const MAX_MEDIA_ART_URL_LENGTH: usize = 4096;
const MAX_MEDIA_ARTWORK_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ACTIVE_LEASES: usize = 64;

/// Extension implementation attached to a Mist runtime.
#[derive(Debug)]
pub struct MediaExtension {
    shared: Arc<Shared>,
    media: Arc<MediaService>,
}

impl MediaExtension {
    #[must_use]
    pub fn new(blobs: Arc<dyn BlobService>, download_directory: PathBuf) -> Arc<Self> {
        let shared = Arc::new(Shared::new(blobs, download_directory));
        let media = Arc::new(MediaService {
            shared: Arc::clone(&shared),
        });
        Arc::new(Self { shared, media })
    }

    #[must_use]
    pub fn media(&self) -> Arc<dyn Media> {
        self.media.clone()
    }

    /// Stores the platform media backend. Watching starts when the extension
    /// is attached (or immediately if already attached).
    pub fn attach_media(self: &Arc<Self>, provider: &Arc<dyn MediaProvider>) {
        *self
            .shared
            .provider
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some((*provider).clone());
        if self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
        {
            self.start_watching();
        }
    }

    fn start_watching(self: &Arc<Self>) {
        let mut control_slot = self
            .shared
            .watcher_control
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if control_slot.is_some() {
            return;
        }
        let Some(provider) = self
            .shared
            .provider
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
        else {
            return;
        };
        let Ok(watch) = provider.watch() else {
            return;
        };
        *control_slot = Some(Arc::clone(&watch.control));
        drop(control_slot);
        let host = self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(host) = host else {
            return;
        };
        let mut watcher = watch.watcher;
        let shared = Arc::clone(&self.shared);
        host.spawn_blocking(Box::new(move || {
            loop {
                match watcher.next() {
                    Ok(Some(players)) => {
                        shared.set_local(&players);
                        shared.publish_snapshot();
                    }
                    Ok(None) | Err(_) => return,
                }
            }
        }));
    }

    /// Registers a callback handler for inbound media commands.
    pub fn set_media_command_handler(self: &Arc<Self>, handler: Arc<dyn MediaCommandHandler>) {
        *self
            .shared
            .command_handler
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(handler);
    }
}

#[async_trait]
impl Extension for MediaExtension {
    fn descriptor(&self) -> mist_sdk::ExtensionDescriptor {
        mist_sdk::ExtensionDescriptor {
            id: "media".to_owned(),
            version: "1".to_owned(),
            channels: vec![CHANNEL.to_owned()],
            protocols: Vec::new(),
        }
    }

    async fn attach(&self, host: Arc<dyn Host>) -> Result<(), mist_sdk::HostError> {
        *self
            .shared
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(host.clone());
        let handler: Arc<dyn ChannelHandler> = Arc::new(MediaHandler {
            shared: Arc::clone(&self.shared),
        });
        host.attach_channel(CHANNEL.to_owned(), handler)?;
        // Callers hold an Arc<MediaExtension>; a raw pointer is not needed
        // because watching only needs Shared plus the provider control.
        let provider = self
            .shared
            .provider
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(provider) = provider {
            let watch = provider
                .watch()
                .map_err(|error| mist_sdk::HostError::Other(error.to_string()))?;
            *self
                .shared
                .watcher_control
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&watch.control));
            let mut watcher = watch.watcher;
            let shared = Arc::clone(&self.shared);
            host.spawn_blocking(Box::new(move || {
                loop {
                    match watcher.next() {
                        Ok(Some(players)) => {
                            shared.set_local(&players);
                            shared.publish_snapshot();
                        }
                        Ok(None) | Err(_) => return,
                    }
                }
            }));
        }
        self.shared.publish_snapshot();
        Ok(())
    }

    async fn shutdown(&self) -> Result<(), mist_sdk::HostError> {
        if let Some(control) = self
            .shared
            .watcher_control
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            control.stop();
        }
        self.shared.release_all_leases();
        Ok(())
    }
}

#[derive(Debug)]
struct Shared {
    host: Mutex<Option<Arc<dyn Host>>>,
    blobs: Arc<dyn BlobService>,
    download_directory: PathBuf,
    watcher_control: Mutex<Option<Arc<dyn MediaWatchControl>>>,
    local_device: Mutex<DeviceInfo>,
    local: RwLock<Vec<MediaPlayer>>,
    remote: RwLock<HashMap<String, (DeviceInfo, Vec<MediaPlayer>)>>,
    events: broadcast::Sender<MediaEvent>,
    provider: Mutex<Option<Arc<dyn MediaProvider>>>,
    command_handler: Mutex<Option<Arc<dyn MediaCommandHandler>>>,
    leases: Mutex<Vec<LeasedBlob>>,
}

impl Shared {
    fn new(blobs: Arc<dyn BlobService>, download_directory: PathBuf) -> Self {
        let (events, _) = broadcast::channel(128);
        Self {
            host: Mutex::new(None),
            blobs,
            download_directory,
            watcher_control: Mutex::new(None),
            local_device: Mutex::new(DeviceInfo {
                display_name: String::new(),
                device_class: mist_sdk::DeviceClass::Other,
                platform: mist_sdk::Platform::Other,
            }),
            local: RwLock::new(Vec::new()),
            remote: RwLock::new(HashMap::new()),
            events,
            provider: Mutex::new(None),
            command_handler: Mutex::new(None),
            leases: Mutex::new(Vec::new()),
        }
    }

    fn host(&self) -> Result<Arc<dyn Host>, MediaError> {
        self.host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| MediaError::Transport {
                reason: "extension is not attached".to_owned(),
            })
    }

    fn local_device(&self) -> DeviceInfo {
        let host = self
            .host
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(host) = host {
            return host.device_info();
        }
        self.local_device
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn keep_lease(&self, blob: LeasedBlob) {
        let mut leases = self.leases.lock().unwrap_or_else(PoisonError::into_inner);
        while leases.len() >= MAX_ACTIVE_LEASES {
            if let Some(oldest) = leases.first().cloned() {
                leases.remove(0);
                self.blobs.release(oldest.lease_id);
            } else {
                break;
            }
        }
        leases.push(blob);
    }

    fn release_all_leases(&self) {
        let leases =
            std::mem::take(&mut *self.leases.lock().unwrap_or_else(PoisonError::into_inner));
        for lease in leases {
            self.blobs.release(lease.lease_id);
        }
    }

    fn list(&self) -> Vec<MediaPlayer> {
        let mut players = self
            .local
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let remote = self.remote.read().unwrap_or_else(PoisonError::into_inner);
        let mut remote_players = remote
            .values()
            .flat_map(|(_, players)| players.iter().cloned())
            .collect::<Vec<_>>();
        remote_players.sort_by(|left, right| {
            left.endpoint_id
                .cmp(&right.endpoint_id)
                .then_with(|| left.name.cmp(&right.name))
                .then_with(|| left.id.cmp(&right.id))
        });
        players.extend(remote_players);
        players
    }

    fn set_local(&self, players: &[LocalPlayer]) {
        let device = self.local_device();
        let next = players
            .iter()
            .map(|player| local_player(&device, player))
            .collect::<Vec<_>>();
        let previous = {
            let mut local = self.local.write().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *local, next.clone())
        };
        for event in diff_events(&previous, &next) {
            let _ = self.events.send(event);
        }
    }

    fn set_remote(&self, endpoint_id: &str, device: &DeviceInfo, players: &[MediaPlayer]) {
        let previous = {
            let mut remote = self.remote.write().unwrap_or_else(PoisonError::into_inner);
            remote
                .insert(endpoint_id.to_owned(), (device.clone(), players.to_vec()))
                .map(|(_, players)| players)
                .unwrap_or_default()
                .into_iter()
                .filter(|player| player.endpoint_id == endpoint_id)
                .collect::<Vec<_>>()
        };
        for event in diff_events(&previous, players) {
            let _ = self.events.send(event);
        }
    }

    /// Broadcasts the local player snapshot to every selected peer.
    fn publish_snapshot(self: &Arc<Self>) {
        let Ok(host) = self.host() else {
            return;
        };
        let players = self.list();
        let targets = host
            .device_manager()
            .list()
            .into_iter()
            .filter(|device| device.selected)
            .map(|device| device.endpoint_id)
            .collect::<Vec<_>>();
        if targets.is_empty() {
            return;
        }
        let shared = Arc::clone(self);
        let spawned_host = Arc::clone(&host);
        host.spawn(Box::pin(async move {
            shared
                .publish_snapshot_async(&spawned_host, players, targets)
                .await;
        }));
    }

    async fn publish_snapshot_async(
        self: &Arc<Self>,
        host: &Arc<dyn Host>,
        players: Vec<MediaPlayer>,
        targets: Vec<String>,
    ) {
        let Ok(snapshot) = self.encode_snapshot(&players, host, &targets).await else {
            return;
        };
        let bytes = wire::MediaFrame {
            body: Some(wire::media_frame::Body::Snapshot(snapshot)),
        }
        .encode_to_vec();
        for target in targets {
            let _ = host
                .send(target, CHANNEL.to_owned(), bytes.clone(), None)
                .await;
        }
    }

    async fn encode_snapshot(
        &self,
        players: &[MediaPlayer],
        host: &Arc<dyn Host>,
        targets: &[String],
    ) -> Result<wire::MediaSnapshot, MediaError> {
        let mut entries = Vec::new();
        for player in players
            .iter()
            .filter(|player| player.origin == MediaOrigin::Local)
        {
            let artwork = self.import_artwork(player, host, targets).await;
            entries.push(wire::MediaState {
                player_id: player.id.clone(),
                name: player.name.clone(),
                status: wire_status(player.status).into(),
                metadata: Some(wire::MediaMetadata {
                    title: player.metadata.title.clone(),
                    artist: player.metadata.artist.clone(),
                    album: player.metadata.album.clone(),
                    art_url: player.metadata.art_url.clone(),
                    duration_ms: player.metadata.duration_ms.unwrap_or_default(),
                    has_duration: player.metadata.duration_ms.is_some(),
                    artwork,
                }),
                capabilities: Some(wire::MediaCapabilities {
                    can_play: player.capabilities.supports(MediaCommand::Play)
                        || player.capabilities.supports(MediaCommand::PlayPause),
                    can_pause: player.capabilities.supports(MediaCommand::Pause)
                        || player.capabilities.supports(MediaCommand::PlayPause),
                    can_go_next: player.capabilities.supports(MediaCommand::Next),
                    can_go_previous: player.capabilities.supports(MediaCommand::Previous),
                }),
                position_ms: player.position_ms.unwrap_or_default(),
                has_position: player.position_ms.is_some(),
            });
        }
        Ok(wire::MediaSnapshot { players: entries })
    }

    async fn import_artwork(
        &self,
        player: &MediaPlayer,
        _host: &Arc<dyn Host>,
        targets: &[String],
    ) -> Option<wire::MediaArtwork> {
        let artwork = player.metadata.artwork.as_ref()?;
        if !artwork.mime_type.starts_with("image/") {
            return None;
        }
        let path = PathBuf::from(&artwork.path);
        let size = std::fs::metadata(&path).ok()?.len();
        if size == 0 || size > MAX_MEDIA_ARTWORK_BYTES {
            return None;
        }
        let blob = self.blobs.import_file(path).await.ok()?;
        for target in targets {
            self.blobs.authorize(target, &blob.hash);
        }
        let hash_bytes = self.blobs.hash_raw(&blob.hash).ok()?;
        self.keep_lease(blob.clone());
        Some(wire::MediaArtwork {
            mime_type: artwork.mime_type.clone(),
            size,
            sha256: hash_bytes,
            ticket: blob.ticket,
        })
    }
}

fn local_player(device: &DeviceInfo, player: &LocalPlayer) -> MediaPlayer {
    MediaPlayer {
        id: player.id.clone(),
        endpoint_id: String::new(),
        name: player.name.clone(),
        device: device.clone(),
        origin: MediaOrigin::Local,
        status: player.status,
        metadata: player.metadata.clone(),
        artwork_path: player.metadata.artwork.as_ref().map(|art| art.path.clone()),
        capabilities: MediaCapabilities {
            commands: player.commands.clone(),
        },
        position_ms: player.position_ms,
    }
}

fn remote_player(
    endpoint_id: &str,
    device: &DeviceInfo,
    player: &wire::MediaState,
    artwork: Option<MediaArtwork>,
) -> MediaPlayer {
    let metadata = player.metadata.as_ref();
    MediaPlayer {
        id: player.player_id.clone(),
        endpoint_id: endpoint_id.to_owned(),
        name: player.name.clone(),
        device: device.clone(),
        origin: MediaOrigin::Remote,
        status: match wire::PlaybackStatus::try_from(player.status) {
            Ok(wire::PlaybackStatus::Playing) => PlaybackStatus::Playing,
            Ok(wire::PlaybackStatus::Paused) => PlaybackStatus::Paused,
            Ok(wire::PlaybackStatus::Stopped) | Err(_) => PlaybackStatus::Stopped,
        },
        metadata: MediaMetadata {
            title: metadata.map(|m| m.title.clone()).unwrap_or_default(),
            artist: metadata.map(|m| m.artist.clone()).unwrap_or_default(),
            album: metadata.map(|m| m.album.clone()).unwrap_or_default(),
            art_url: metadata.map(|m| m.art_url.clone()).unwrap_or_default(),
            artwork: artwork.clone(),
            duration_ms: metadata.filter(|m| m.has_duration).map(|m| m.duration_ms),
        },
        artwork_path: artwork.map(|artwork| artwork.path),
        capabilities: {
            let capabilities = player.capabilities.as_ref();
            let mut commands = Vec::new();
            if capabilities.is_some_and(|c| c.can_play) {
                commands.push(MediaCommand::Play);
            }
            if capabilities.is_some_and(|c| c.can_pause) {
                commands.push(MediaCommand::Pause);
            }
            if capabilities.is_some_and(|c| c.can_go_next) {
                commands.push(MediaCommand::Next);
            }
            if capabilities.is_some_and(|c| c.can_go_previous) {
                commands.push(MediaCommand::Previous);
            }
            MediaCapabilities { commands }
        },
        position_ms: player.has_position.then_some(player.position_ms),
    }
}

fn diff_events(previous: &[MediaPlayer], next: &[MediaPlayer]) -> Vec<MediaEvent> {
    let mut events = Vec::new();
    for player in next {
        match previous.iter().find(|known| known.id == player.id) {
            Some(known) if known == player => {}
            Some(_) => events.push(MediaEvent {
                kind: MediaEventKind::Changed,
                player: player.clone(),
            }),
            None => events.push(MediaEvent {
                kind: MediaEventKind::Added,
                player: player.clone(),
            }),
        }
    }
    for player in previous {
        if !next.iter().any(|known| known.id == player.id) {
            events.push(MediaEvent {
                kind: MediaEventKind::Removed,
                player: player.clone(),
            });
        }
    }
    events
}

fn wire_status(status: PlaybackStatus) -> wire::PlaybackStatus {
    match status {
        PlaybackStatus::Playing => wire::PlaybackStatus::Playing,
        PlaybackStatus::Paused => wire::PlaybackStatus::Paused,
        PlaybackStatus::Stopped => wire::PlaybackStatus::Stopped,
    }
}

fn wire_command(command: MediaCommand) -> wire::MediaCommand {
    match command {
        MediaCommand::Play => wire::MediaCommand::Play,
        MediaCommand::Pause => wire::MediaCommand::Pause,
        MediaCommand::PlayPause => wire::MediaCommand::PlayPause,
        MediaCommand::Stop => wire::MediaCommand::Stop,
        MediaCommand::Next => wire::MediaCommand::Next,
        MediaCommand::Previous => wire::MediaCommand::Previous,
    }
}

fn decode_command(value: i32) -> Option<MediaCommand> {
    match wire::MediaCommand::try_from(value) {
        Ok(wire::MediaCommand::Play) => Some(MediaCommand::Play),
        Ok(wire::MediaCommand::Pause) => Some(MediaCommand::Pause),
        Ok(wire::MediaCommand::PlayPause) => Some(MediaCommand::PlayPause),
        Ok(wire::MediaCommand::Stop) => Some(MediaCommand::Stop),
        Ok(wire::MediaCommand::Next) => Some(MediaCommand::Next),
        Ok(wire::MediaCommand::Previous) => Some(MediaCommand::Previous),
        Err(_) => None,
    }
}

#[derive(Debug)]
struct MediaService {
    shared: Arc<Shared>,
}

#[async_trait]
impl Media for MediaService {
    fn list(&self) -> Vec<MediaPlayer> {
        self.shared.list()
    }

    fn subscribe(&self) -> Arc<dyn MediaEventStream> {
        Arc::new(MediaStream {
            receiver: Arc::new(AsyncMutex::new(self.shared.events.subscribe())),
        })
    }

    async fn command(&self, player_id: String, command: MediaCommand) -> Result<(), MediaError> {
        let player = self
            .shared
            .list()
            .into_iter()
            .find(|player| player.id == player_id)
            .ok_or_else(|| MediaError::UnknownPlayer {
                player_id: player_id.clone(),
            })?;
        match player.origin {
            MediaOrigin::Local => {
                let provider = self
                    .shared
                    .provider
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if let Some(provider) = provider {
                    return provider
                        .command(&player_id, command)
                        .await
                        .map_err(|error| MediaError::Transport {
                            reason: error.to_string(),
                        });
                }
                let handler = self
                    .shared
                    .command_handler
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if let Some(handler) = handler {
                    return handler.command(player_id, command);
                }
                Err(MediaError::Transport {
                    reason: "no local media backend".to_owned(),
                })
            }
            MediaOrigin::Remote => {
                let host = self.shared.host()?;
                let bytes = wire::MediaFrame {
                    body: Some(wire::media_frame::Body::Command(
                        wire::MediaCommandRequest {
                            player_id,
                            command: wire_command(command).into(),
                        },
                    )),
                }
                .encode_to_vec();
                host.send(player.endpoint_id, CHANNEL.to_owned(), bytes, None)
                    .await
                    .map_err(|error| MediaError::Transport {
                        reason: error.to_string(),
                    })
            }
        }
    }

    fn publish_local(&self, players: Vec<MediaPlayer>) -> Result<(), MediaError> {
        let local = players
            .into_iter()
            .filter(|player| player.origin == MediaOrigin::Local)
            .map(|player| LocalPlayer {
                id: player.id,
                name: player.name,
                status: player.status,
                metadata: player.metadata,
                commands: player.capabilities.commands,
                position_ms: player.position_ms,
            })
            .collect::<Vec<_>>();
        self.shared.set_local(&local);
        self.shared.publish_snapshot();
        Ok(())
    }
}

#[derive(Debug)]
struct MediaStream {
    receiver: Arc<AsyncMutex<broadcast::Receiver<MediaEvent>>>,
}

#[async_trait]
impl MediaEventStream for MediaStream {
    async fn next(&self) -> Result<MediaEvent, MediaError> {
        self.receiver
            .lock()
            .await
            .recv()
            .await
            .map_err(|error| match error {
                broadcast::error::RecvError::Closed => MediaError::Closed,
                broadcast::error::RecvError::Lagged(count) => MediaError::Lagged { count },
            })
    }
}

#[derive(Debug)]
struct MediaHandler {
    shared: Arc<Shared>,
}

impl MediaHandler {
    async fn download_artwork(
        &self,
        source: &str,
        artwork: &wire::MediaArtwork,
    ) -> Option<MediaArtwork> {
        if !artwork.mime_type.starts_with("image/")
            || artwork.size == 0
            || artwork.size > MAX_MEDIA_ARTWORK_BYTES
        {
            return None;
        }
        let ticket = self.shared.blobs.inspect_ticket(&artwork.ticket).ok()?;
        if ticket.recursive || ticket.provider_id != source {
            return None;
        }
        let hash_bytes = self.shared.blobs.hash_raw(&ticket.hash).ok()?;
        if hash_bytes != artwork.sha256 {
            return None;
        }
        self.shared
            .blobs
            .download(source, &ticket.hash)
            .await
            .ok()?;
        let actual = self.shared.blobs.blob_size(&ticket.hash).await.ok()?;
        if actual != artwork.size || actual > MAX_MEDIA_ARTWORK_BYTES {
            return None;
        }
        let path = self
            .shared
            .blobs
            .export_unique(
                &ticket.hash,
                self.shared.download_directory.clone(),
                &format!("{}.art", ticket.hash),
            )
            .await
            .ok()?;
        Some(MediaArtwork {
            mime_type: artwork.mime_type.clone(),
            path: path.to_string_lossy().into_owned(),
        })
    }
}

#[async_trait]
impl ChannelHandler for MediaHandler {
    async fn handle_frame(&self, source: String, payload: Vec<u8>) -> Result<(), ChannelError> {
        let frame =
            wire::MediaFrame::decode(payload.as_slice()).map_err(|error| error.to_string())?;
        let host = self.shared.host().map_err(|error| error.to_string())?;
        match frame.body {
            Some(wire::media_frame::Body::Snapshot(snapshot)) => {
                let device = host
                    .device_manager()
                    .get(source.clone())
                    .map_err(|_| {
                        ChannelError::new(
                            mist_sdk::ChannelErrorCode::Rejected,
                            "media snapshot source is not paired",
                        )
                    })?
                    .device;
                let mut players = Vec::with_capacity(snapshot.players.len());
                for player in &snapshot.players {
                    if player.player_id.is_empty()
                        || player.player_id.len() > MAX_MEDIA_ID_LENGTH
                        || player.name.chars().count() > MAX_MEDIA_NAME_LENGTH
                    {
                        continue;
                    }
                    if let Some(metadata) = player.metadata.as_ref()
                        && (metadata.title.chars().count() > MAX_MEDIA_TEXT_LENGTH
                            || metadata.artist.chars().count() > MAX_MEDIA_TEXT_LENGTH
                            || metadata.album.chars().count() > MAX_MEDIA_TEXT_LENGTH
                            || metadata.art_url.len() > MAX_MEDIA_ART_URL_LENGTH)
                    {
                        continue;
                    }
                    let artwork = match player
                        .metadata
                        .as_ref()
                        .and_then(|metadata| metadata.artwork.as_ref())
                    {
                        Some(artwork) => self.download_artwork(&source, artwork).await,
                        None => None,
                    };
                    let player = remote_player(&source, &device, player, artwork);
                    players.push(player);
                }
                self.shared.set_remote(&source, &device, &players);
            }
            Some(wire::media_frame::Body::Command(request)) => {
                let Some(command) = decode_command(request.command) else {
                    return Err("unknown media command".to_owned().into());
                };
                let provider = self
                    .shared
                    .provider
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if let Some(provider) = provider {
                    let _ = provider.command(&request.player_id, command).await;
                    return Ok(());
                }
                let handler = self
                    .shared
                    .command_handler
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone();
                if let Some(handler) = handler {
                    let _ = handler.command(request.player_id, command);
                }
                let _ = &host;
            }
            None => return Err("empty media frame".to_owned().into()),
        }
        Ok(())
    }
}

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
