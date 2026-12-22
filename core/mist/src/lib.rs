//! Public runtime facade for Mist embedding applications.
//!
//! Embedding applications depend on this crate, `mist-sdk`, and the selected
//! `mist-ext-*` extensions. The `mist-core` implementation crate stays private
//! to this facade.
//!
//! [`MistFactory`] constructs a runtime from an [`AppConfig`] and
//! [`DeviceInfo`], applies host configuration (transports, address lookups,
//! secret stores, extensions), and binds the runtime asynchronously.
//! [`MistRuntime`] is the running root exposing identity, devices, pairing, the
//! extension host, and shutdown.
//!
//! This crate exposes the concrete runtime builder/root types rather than
//! hiding them behind additional traits: extensions already depend only on the
//! transport-agnostic `mist-sdk` contract, while embedders need the explicit
//! builder hooks (`custom_transport`, `address_lookup`, `local_only`,
//! `platform_secrets`, `secrets`, `secrets_with_fallback`, `extension`).

pub use mist_core::host::{MistFactory, MistRuntime};
pub use mist_sdk::{
    AppConfig, CHANNEL_ALPN_PREFIX, CHANNEL_ENVELOPE_VERSION, ChannelError, ChannelErrorCode,
    ChannelHandler, ChannelHost, ChannelResponse, ConnectionTransport, DeviceClass, DeviceError,
    DeviceEvent, DeviceEventError, DeviceEventKind, DeviceEventStream, DeviceInfo, DeviceManager,
    DeviceStatus, ExecutorHost, Extension, ExtensionDescriptor, ExtensionDescriptorError, Host,
    HostError, IrohTransportHost, KvHost, MAX_CHANNEL_ERROR_MESSAGE_BYTES, MAX_CHANNEL_FRAME_SIZE,
    ManagedDevice, Pairing, PairingError, PairingOffer, Platform, ProtocolHandler, SESSION_ALPN,
    SecretHost, SecretStore, SecretStoreError, ShutdownError, StartupError, channel_alpn,
    decode_channel_response, encode_channel_response, validate_channel_name, validate_descriptor,
    validate_descriptors,
};
