//! Shared native runtime for Mist.
//!
//! The app-facing API is defined by `mist-app-contract`. This crate owns its
//! Iroh, persistence, protocol, and executor implementations and exposes only a
//! narrow host construction seam.

mod capability;
mod clipboard;
mod device;
mod media;
mod notification;
mod pairing;
mod protocol;
mod runtime;
mod secrets;
mod storage;
mod transfer;
mod vault;
mod vault_resolver;

pub mod host;

pub(crate) use mist_app_contract::{
    ActivatedNotificationAction, Capabilities, Capability, CapabilityDirection, CapabilityError,
    CapabilityPreference, CapabilityState, Clipboard, ClipboardContent, ClipboardError,
    ConnectionTransport, ConsumedNotification, DeviceClass, DeviceError, DeviceEvent,
    DeviceEventKind, DeviceInfo, DeviceManager, DeviceStatus, FileInboxStream, FileOffer,
    FileOfferStream, FileShare, FileTransfer, LocalCapability, ManagedDevice, Media,
    MediaCapabilities, MediaCommand, MediaCommandHandler, MediaError, MediaEvent, MediaMetadata,
    MediaOrigin, MediaPlayer, MistApp, Notification, NotificationAction, NotificationChannel,
    NotificationError, NotificationImage, NotificationKind, Pairing, PeerCapabilities, Platform,
    PlaybackStatus, ReceivedClipboard, ReceivedFile, ReceivedNotification, TransferError,
    VaultResolver, Vaults,
};

/// Iroh application protocol negotiated by every Mist connection.
pub(crate) const MIST_ALPN: &[u8] = b"mist/1";

/// Dedicated ALPN for vault key and membership grants between paired devices.
pub(crate) const VAULT_ALPN: &[u8] = b"mist/vault/1";

uniffi::setup_scaffolding!();
