//! Public extension API for Mist.
//!
//! This crate contains the contracts shared by the Mist runtime and its
//! extensions: device and pairing management, the authenticated channel and
//! protocol seams, and the [`Host`] trait extensions use to reach the runtime.
//! The runtime owns identity, pairing, devices, and transport; extensions own
//! feature protocols and payload formats.

mod channel;
mod config;
mod device;
mod error;
mod extension;
mod host;
mod pairing;
#[cfg(feature = "iroh")]
mod protocol;

pub use channel::{
    CHANNEL_ALPN_PREFIX, CHANNEL_ENVELOPE_VERSION, ChannelError, ChannelErrorCode, ChannelHandler,
    ChannelResponse, MAX_CHANNEL_ERROR_MESSAGE_BYTES, MAX_CHANNEL_FRAME_SIZE, SESSION_ALPN,
    channel_alpn, decode_channel_response, encode_channel_response, validate_channel_name,
};
pub use config::{AppConfig, SecretStore, SecretStoreError};
pub use device::{
    ConnectionTransport, DeviceClass, DeviceError, DeviceEvent, DeviceEventError, DeviceEventKind,
    DeviceEventStream, DeviceInfo, DeviceManager, DeviceStatus, ManagedDevice, Platform,
};
pub use error::{ShutdownError, StartupError};
pub use extension::{
    Extension, ExtensionDescriptor, ExtensionDescriptorError, validate_descriptor,
    validate_descriptors,
};
pub use host::{ChannelHost, ExecutorHost, Host, HostError, KvHost, SecretHost};
pub use pairing::{PairedPeer, Pairing, PairingError, PairingOffer};
#[cfg(feature = "iroh")]
pub use protocol::{IrohTransportHost, ProtocolHandler};

#[cfg(feature = "ffi")]
uniffi::setup_scaffolding!();
