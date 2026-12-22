//! Native runtime ownership and construction.

mod address_publisher;
mod builder;
mod host_impl;
mod lifecycle;
mod outbox;
mod registry;

use std::collections::HashMap;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};

use futures_util::StreamExt;
use iroh::endpoint::{
    BindError, ConnectError, ConnectingError, Connection, RecvStream, SendStream,
};
use iroh::{Endpoint, EndpointAddr, EndpointId};
use mist_sdk::{
    CHANNEL_ALPN_PREFIX, ChannelHandler, DeviceError, DeviceEvent, DeviceInfo, DeviceManager,
    Extension, Host, HostError, ManagedDevice, Pairing, ProtocolHandler, ShutdownError,
};
use thiserror::Error;
use tokio::runtime::Handle;
use tokio::sync::{Mutex, broadcast, mpsc};

use self::address_publisher::PublishedAddresses;
use self::outbox::{Outbound, Outbox, OutboxError, OutboxSendError};
use self::registry::DeviceRegistry;
use crate::MIST_ALPN;
use crate::channel::{ChannelRegistry, accept_channel_connection};
use crate::device::RuntimeDeviceManager;
use crate::pairing::IrohPairing;
use crate::protocol::wire::{ControlFrame, PairingAuthenticate, control_frame};
use crate::protocol::{
    address_snapshot, decode_address_snapshot, decode_session_hello, read_control_frame,
    session_hello, write_control_frame,
};
use crate::storage::{AddressSource, StateStore, StoreError};
use mist_sdk::SecretStore;

pub(crate) use builder::MistBuilder;
pub(crate) use lifecycle::{Lifecycle, LifecycleState};

/// Failure while constructing or connecting a Mist runtime.
#[derive(Debug, Error)]
pub(crate) enum MistError {
    /// The local Iroh endpoint could not be bound.
    #[error("failed to bind the Mist endpoint: {0}")]
    Bind(#[from] BindError),
    /// An outgoing connection could not be established.
    #[error("failed to connect to the Mist peer: {0}")]
    Connect(#[from] ConnectError),
    /// An incoming connection failed during its handshake.
    #[error("failed to accept the Mist peer: {0}")]
    Accept(#[from] ConnectingError),
    /// Persisted identity, trust, or address state could not be loaded.
    #[error("Mist state storage failed: {0}")]
    Storage(#[from] StoreError),
    /// Device identity or extension secrets could not be read or written.
    #[error("Mist secret storage failed: {0}")]
    Secret(#[from] mist_sdk::SecretStoreError),
    /// The runtime could not obtain a Tokio executor.
    #[error("Mist executor failed: {reason}")]
    Executor { reason: String },
}

pub(crate) struct IncomingPairingAttempt {
    pub(crate) connection: Connection,
    pub(crate) send: SendStream,
    pub(crate) recv: RecvStream,
    pub(crate) token: [u8; 32],
}

impl std::fmt::Debug for IncomingPairingAttempt {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("IncomingPairingAttempt")
            .field("remote_id", &self.connection.remote_id())
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub(crate) struct Session {
    endpoint: Endpoint,
    app_id: String,
    device_info: DeviceInfo,
    devices: DeviceRegistry,
    store: Arc<dyn StateStore>,
    local_addresses: tokio::sync::watch::Receiver<Option<PublishedAddresses>>,
    address_revisions: StdMutex<HashMap<(EndpointId, u64), u64>>,
    pairing_attempts_tx: mpsc::Sender<IncomingPairingAttempt>,
    pairing_attempts_rx: Arc<Mutex<mpsc::Receiver<IncomingPairingAttempt>>>,
    outbox: Outbox,
    channels: Arc<ChannelRegistry>,
    protocols: Arc<ProtocolRegistry>,
    accepted_alpns: StdMutex<Vec<Vec<u8>>>,
    secrets: Arc<dyn SecretStore>,
    executor: Handle,
    lifecycle: Arc<Lifecycle>,
}

impl Session {
    #[allow(clippy::too_many_arguments)]
    fn new(
        endpoint: Endpoint,
        app_id: &str,
        device_info: &DeviceInfo,
        store: Arc<dyn StateStore>,
        local_addresses: tokio::sync::watch::Receiver<Option<PublishedAddresses>>,
        secrets: Arc<dyn SecretStore>,
        executor: Handle,
        lifecycle: Arc<Lifecycle>,
    ) -> Result<Arc<Self>, StoreError> {
        let (pairing_attempts_tx, pairing_attempts_rx) = mpsc::channel(32);
        let devices = DeviceRegistry::new(store.load_devices()?);
        let accepted_alpns = vec![MIST_ALPN.to_vec()];
        Ok(Arc::new(Self {
            endpoint,
            app_id: app_id.to_owned(),
            device_info: device_info.clone(),
            devices,
            store,
            local_addresses,
            address_revisions: StdMutex::new(HashMap::new()),
            pairing_attempts_tx,
            pairing_attempts_rx: Arc::new(Mutex::new(pairing_attempts_rx)),
            outbox: Outbox::default(),
            channels: Arc::new(ChannelRegistry::new()),
            protocols: Arc::new(ProtocolRegistry::default()),
            accepted_alpns: StdMutex::new(accepted_alpns),
            secrets,
            executor,
            lifecycle,
        }))
    }

    fn start(self: &Arc<Self>) {
        let session = Arc::clone(self);
        self.executor
            .spawn(async move { session.accept_connections().await });
    }

    pub(crate) fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub(crate) fn app_id(&self) -> &str {
        &self.app_id
    }

    pub(crate) fn device_info(&self) -> &DeviceInfo {
        &self.device_info
    }

    pub(crate) fn secrets(&self) -> &Arc<dyn SecretStore> {
        &self.secrets
    }

    pub(crate) fn lifecycle(&self) -> &Arc<Lifecycle> {
        &self.lifecycle
    }

    pub(crate) fn channels(&self) -> &Arc<ChannelRegistry> {
        &self.channels
    }

    pub(crate) fn state_store(&self) -> &Arc<dyn StateStore> {
        &self.store
    }

    pub(crate) fn outbox(&self) -> &Outbox {
        &self.outbox
    }

    fn enable_alpn(&self, alpn: Vec<u8>) {
        let mut accepted = self
            .accepted_alpns
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !accepted.iter().any(|existing| existing == &alpn) {
            accepted.push(alpn);
            self.endpoint.set_alpns(accepted.clone());
        }
    }

    pub(crate) fn attach_channel(
        &self,
        owner: &str,
        name: &str,
        handler: Arc<dyn ChannelHandler>,
    ) -> Result<(), HostError> {
        self.lifecycle.check_running()?;
        let alpn = self.channels.register(owner, name, handler)?;
        self.enable_alpn(alpn);
        Ok(())
    }

    pub(crate) fn attach_protocol(
        &self,
        owner: &str,
        alpn: Vec<u8>,
        handler: Arc<dyn ProtocolHandler>,
    ) -> Result<(), HostError> {
        self.lifecycle.check_running()?;
        self.protocols.register(owner, &alpn, handler)?;
        self.enable_alpn(alpn);
        Ok(())
    }

    pub(crate) fn channel_registered(&self, name: &str) -> bool {
        self.channels.contains(name)
    }

    pub(crate) fn unregister_owner(&self, owner: &str) {
        let channel_names = self.channels.unregister_owner(owner);
        let protocol_alpns = self.protocols.unregister_owner(owner);
        let mut removed_alpns: Vec<Vec<u8>> = protocol_alpns;
        removed_alpns.extend(
            channel_names
                .iter()
                .map(|name| mist_sdk::channel_alpn(name)),
        );
        if removed_alpns.is_empty() {
            return;
        }
        let mut accepted = self
            .accepted_alpns
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = accepted.len();
        accepted.retain(|alpn| !removed_alpns.contains(alpn));
        if accepted.len() != before {
            self.endpoint.set_alpns(accepted.clone());
        }
    }

    pub(crate) fn devices_contains(&self, endpoint_id: EndpointId) -> bool {
        self.devices.contains(endpoint_id)
    }

    pub(crate) fn executor(&self) -> &Handle {
        &self.executor
    }

    pub(crate) fn devices(&self) -> Vec<ManagedDevice> {
        self.devices.devices()
    }

    pub(crate) fn contains_device(&self, endpoint_id: EndpointId) -> bool {
        self.devices.contains(endpoint_id)
    }

    pub(crate) fn device(&self, endpoint_id: EndpointId) -> Option<ManagedDevice> {
        self.devices.device(endpoint_id)
    }

    pub(crate) fn subscribe_devices(&self) -> broadcast::Receiver<DeviceEvent> {
        self.devices.subscribe()
    }

    pub(crate) async fn next_pairing_attempt(&self) -> Option<IncomingPairingAttempt> {
        self.pairing_attempts_rx.lock().await.recv().await
    }

    pub(crate) async fn connect_candidate(
        &self,
        peer: EndpointAddr,
    ) -> Result<Connection, MistError> {
        let expected_id = peer.id;
        let connection = self.endpoint.connect(peer, MIST_ALPN).await?;
        debug_assert_eq!(connection.remote_id(), expected_id);
        Ok(connection)
    }

    pub(crate) fn install(
        self: &Arc<Self>,
        connection: Connection,
        device: DeviceInfo,
        addresses: &[iroh::TransportAddr],
    ) -> Result<Connection, StoreError> {
        let endpoint_id = connection.remote_id();
        self.store.upsert_device(endpoint_id, &device, true)?;
        self.sync_addresses(endpoint_id, AddressSource::AuthenticatedPeer, addresses)?;
        let generation = self
            .devices
            .install(endpoint_id, device, connection.clone());
        self.start_connection_worker(connection.clone(), generation);
        self.start_address_publisher(connection.clone());
        self.start_outbox_flush(endpoint_id);
        Ok(connection)
    }

    pub(crate) fn add_pairing_addresses(
        &self,
        endpoint_id: EndpointId,
        addresses: &[iroh::TransportAddr],
    ) -> Result<(), StoreError> {
        self.store
            .add_addresses(endpoint_id, AddressSource::PairingOffer, addresses)
    }

    fn sync_addresses(
        &self,
        endpoint_id: EndpointId,
        source: AddressSource,
        addresses: &[iroh::TransportAddr],
    ) -> Result<(), StoreError> {
        use std::collections::BTreeSet;

        let previous = self
            .store
            .load_addresses_from(endpoint_id, source)?
            .into_iter()
            .collect::<BTreeSet<_>>();
        let current = addresses.iter().cloned().collect::<BTreeSet<_>>();
        let added = current.difference(&previous).cloned().collect::<Vec<_>>();
        let removed = previous.difference(&current).cloned().collect::<Vec<_>>();
        self.store.add_addresses(endpoint_id, source, &added)?;
        self.store.remove_addresses(endpoint_id, source, &removed)
    }

    fn start_address_publisher(self: &Arc<Self>, connection: Connection) {
        let mut updates = self.local_addresses.clone();
        let lifecycle = Arc::clone(self.lifecycle());
        self.executor.spawn(async move {
            loop {
                let update = updates.borrow_and_update().clone();
                if let Some(update) = update {
                    let Ok(mut stream) = connection.open_uni().await else {
                        return;
                    };
                    let frame = ControlFrame {
                        body: Some(control_frame::Body::AddressSnapshot(address_snapshot(
                            update.revision,
                            update.addresses,
                        ))),
                    };
                    if write_control_frame(&mut stream, &frame).await.is_err()
                        || stream.finish().is_err()
                    {
                        return;
                    }
                }
                tokio::select! {
                    _ = connection.closed() => return,
                    () = lifecycle.closed() => return,
                    changed = updates.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                }
            }
        });
    }

    fn start_connection_worker(self: &Arc<Self>, connection: Connection, generation: u64) {
        let session = Arc::clone(self);
        self.executor.spawn(async move {
            let endpoint_id = connection.remote_id();
            let mut path_events = connection.path_events();
            loop {
                tokio::select! {
                    _ = connection.closed() => break,
                    () = session.lifecycle().closed() => break,
                    event = path_events.next() => {
                        if event.is_none() {
                            break;
                        }
                        session.devices.notify_changed(endpoint_id, generation);
                    }
                    incoming = connection.accept_uni() => {
                        let Ok(stream) = incoming else { break };
                        let session = Arc::clone(&session);
                        let executor = session.executor.clone();
                        executor.spawn(async move {
                            session.receive_control_frame(endpoint_id, generation, stream).await;
                        });
                    }
                }
            }
            session
                .address_revisions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&(endpoint_id, generation));
            session.devices.mark_disconnected(endpoint_id, generation);
        });
    }

    async fn receive_control_frame(
        self: &Arc<Self>,
        endpoint_id: EndpointId,
        generation: u64,
        mut stream: RecvStream,
    ) {
        let Ok(frame) = read_control_frame(&mut stream).await else {
            return;
        };
        if let Some(control_frame::Body::AddressSnapshot(snapshot)) = frame.body
            && self.accept_address_revision(endpoint_id, generation, snapshot.revision)
            && let Ok(addresses) = decode_address_snapshot(snapshot)
        {
            let _ = self.sync_addresses(endpoint_id, AddressSource::AuthenticatedPeer, &addresses);
        }
    }

    fn accept_address_revision(
        &self,
        endpoint_id: EndpointId,
        generation: u64,
        revision: u64,
    ) -> bool {
        let mut revisions = self
            .address_revisions
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let current = revisions.entry((endpoint_id, generation)).or_insert(0);
        if revision <= *current {
            false
        } else {
            *current = revision;
            true
        }
    }

    async fn accept_connections(self: Arc<Self>) {
        let mut closed = self.lifecycle.subscribe_closed();
        loop {
            if !self.lifecycle.is_running() {
                break;
            }
            let incoming = tokio::select! {
                _ = closed.changed() => {
                    if *closed.borrow() { break; }
                    continue;
                }
                incoming = self.endpoint.accept() => incoming,
            };
            let Some(incoming) = incoming else { break };
            let session = Arc::clone(&self);
            self.executor.spawn(async move {
                let Ok(connection) = incoming.await else {
                    return;
                };
                if !session.lifecycle.is_running() {
                    connection.close(2_u32.into(), b"Mist runtime closed");
                    return;
                }
                let alpn = connection.alpn();
                if let Some(handler) = session.protocols.handler(alpn) {
                    let source = connection.remote_id();
                    if !session.devices_contains(source) {
                        connection.close(2_u32.into(), b"unpaired endpoint");
                        return;
                    }
                    handler.handle_connection(connection).await;
                } else if alpn.starts_with(CHANNEL_ALPN_PREFIX.as_bytes()) {
                    accept_channel_connection(session, connection).await;
                } else {
                    session.route_connection(connection).await;
                }
            });
        }
    }

    async fn route_connection(self: Arc<Self>, connection: Connection) {
        let Ok((mut send, mut recv)) = connection.accept_bi().await else {
            return;
        };
        let Ok(frame) = read_control_frame(&mut recv).await else {
            return;
        };
        match frame.body {
            Some(control_frame::Body::PairingAuthenticate(PairingAuthenticate {
                pairing_token,
            })) => {
                let Ok(token) = pairing_token.as_slice().try_into() else {
                    return;
                };
                let _ = self
                    .pairing_attempts_tx
                    .send(IncomingPairingAttempt {
                        connection,
                        send,
                        recv,
                        token,
                    })
                    .await;
            }
            Some(control_frame::Body::SessionHello(hello)) => {
                let endpoint_id = connection.remote_id();
                if !self.devices.contains(endpoint_id) {
                    connection.close(2_u32.into(), b"unpaired endpoint");
                    return;
                }
                let Ok(peer) = decode_session_hello(hello) else {
                    return;
                };
                let response = ControlFrame {
                    body: Some(control_frame::Body::SessionHello(session_hello(
                        self.device_info(),
                        self.endpoint.addr(),
                    ))),
                };
                if write_control_frame(&mut send, &response).await.is_err() {
                    return;
                }
                if send.finish().is_err() {
                    return;
                }
                let _ = self.install(connection, peer.device, &peer.addresses);
            }
            _ => connection.close(2_u32.into(), b"unexpected session handshake"),
        }
    }

    pub(crate) async fn connect_device(
        self: &Arc<Self>,
        endpoint_id: EndpointId,
    ) -> Result<(), DeviceError> {
        if !self.lifecycle.is_running() {
            return Err(DeviceError::Closed);
        }
        self.devices
            .device_info(endpoint_id)
            .ok_or_else(|| DeviceError::UnknownDevice {
                endpoint_id: endpoint_id.to_string(),
            })?;
        if self.devices.connection(endpoint_id).is_some() {
            return Ok(());
        }
        self.devices.set_connecting(endpoint_id)?;
        let result = async {
            let connection = self
                .endpoint
                .connect(endpoint_id, MIST_ALPN)
                .await
                .map_err(|error| DeviceError::Connect {
                    reason: error.to_string(),
                })?;
            let (mut send, mut recv) =
                connection
                    .open_bi()
                    .await
                    .map_err(|error| DeviceError::Protocol {
                        reason: error.to_string(),
                    })?;
            write_control_frame(
                &mut send,
                &ControlFrame {
                    body: Some(control_frame::Body::SessionHello(session_hello(
                        self.device_info(),
                        self.endpoint.addr(),
                    ))),
                },
            )
            .await
            .map_err(|error| DeviceError::Protocol {
                reason: error.to_string(),
            })?;
            let response =
                read_control_frame(&mut recv)
                    .await
                    .map_err(|error| DeviceError::Protocol {
                        reason: error.to_string(),
                    })?;
            let Some(control_frame::Body::SessionHello(hello)) = response.body else {
                return Err(DeviceError::Protocol {
                    reason: "peer did not return a session hello".to_owned(),
                });
            };
            let peer = decode_session_hello(hello).map_err(|error| DeviceError::Protocol {
                reason: error.to_string(),
            })?;
            send.finish().map_err(|error| DeviceError::Protocol {
                reason: error.to_string(),
            })?;
            self.install(connection, peer.device, &peer.addresses)
                .map_err(|error| DeviceError::Storage {
                    reason: error.to_string(),
                })?;
            Ok(())
        }
        .await;
        if result.is_err() {
            self.devices.clear_connecting(endpoint_id);
        }
        result
    }

    pub(crate) fn select_device(
        &self,
        endpoint_id: EndpointId,
        selected: bool,
    ) -> Result<(), DeviceError> {
        if !self.lifecycle.is_running() {
            return Err(DeviceError::Closed);
        }
        if !self.devices.contains(endpoint_id) {
            return Err(DeviceError::UnknownDevice {
                endpoint_id: endpoint_id.to_string(),
            });
        }
        self.store
            .set_selected(endpoint_id, selected)
            .map_err(|error| DeviceError::Storage {
                reason: error.to_string(),
            })?;
        self.devices.select(endpoint_id, selected)
    }

    pub(crate) fn disconnect_device(&self, endpoint_id: EndpointId) -> Result<(), DeviceError> {
        if !self.lifecycle.is_running() {
            return Err(DeviceError::Closed);
        }
        self.devices.disconnect(endpoint_id)
    }

    pub(crate) fn forget_device(&self, endpoint_id: EndpointId) -> Result<(), DeviceError> {
        if !self.lifecycle.is_running() {
            return Err(DeviceError::Closed);
        }
        if !self.devices.contains(endpoint_id) {
            return Err(DeviceError::UnknownDevice {
                endpoint_id: endpoint_id.to_string(),
            });
        }
        self.store
            .forget_device(endpoint_id)
            .map_err(|error| DeviceError::Storage {
                reason: error.to_string(),
            })?;
        self.devices.forget(endpoint_id)
    }

    /// Queues one channel frame and starts a flush when possible.
    ///
    /// # Errors
    ///
    /// Returns [`HostError::OutboxFull`] when the endpoint queue is at its
    /// message or byte limit.
    pub(crate) fn queue_frame(
        self: &Arc<Self>,
        endpoint_id: EndpointId,
        message: Outbound,
    ) -> Result<(), HostError> {
        self.outbox
            .push(endpoint_id, message)
            .map_err(|error| match error {
                OutboxError::Full { reason } => HostError::OutboxFull {
                    endpoint_id: endpoint_id.to_string(),
                    reason,
                },
            })?;
        self.start_outbox_flush(endpoint_id);
        Ok(())
    }

    /// Drains the endpoint's outbox in order.
    fn start_outbox_flush(self: &Arc<Self>, endpoint_id: EndpointId) {
        if !self.outbox.begin_flush(endpoint_id) {
            return;
        }
        let session = Arc::clone(self);
        self.executor.spawn(async move {
            while let Some(message) = session.outbox.next(endpoint_id) {
                match outbox::send(&session.endpoint, endpoint_id, &message).await {
                    Ok(()) => session.outbox.complete(endpoint_id, &message),
                    Err(OutboxSendError::Retryable { .. }) => {
                        let retry = session.outbox.requeue_front(endpoint_id, message);
                        if retry {
                            session.start_outbox_flush(endpoint_id);
                        }
                        break;
                    }
                    Err(OutboxSendError::Permanent { reason }) => {
                        eprintln!(
                            "mist-core: dropped channel frame for {endpoint_id} on {:?}: {reason}",
                            message.channel
                        );
                        session.outbox.complete(endpoint_id, &message);
                    }
                }
            }
        });
    }

    async fn close(&self) {
        self.devices.close_all();
        self.endpoint.close().await;
    }
}

type OwnedProtocolHandler = (String, Arc<dyn ProtocolHandler>);

/// Raw transport protocol handlers registered by extensions.
#[derive(Debug, Default)]
struct ProtocolRegistry {
    handlers: StdMutex<HashMap<Vec<u8>, OwnedProtocolHandler>>,
}

impl ProtocolRegistry {
    fn register(
        &self,
        owner: &str,
        alpn: &[u8],
        handler: Arc<dyn ProtocolHandler>,
    ) -> Result<(), HostError> {
        if alpn.is_empty() || alpn.len() > 255 {
            return Err(HostError::InvalidDescriptor {
                name: owner.to_owned(),
                reason: "protocol ALPN must contain between 1 and 255 bytes".to_owned(),
            });
        }
        if alpn == mist_sdk::SESSION_ALPN || alpn.starts_with(CHANNEL_ALPN_PREFIX.as_bytes()) {
            return Err(HostError::InvalidDescriptor {
                name: owner.to_owned(),
                reason: format!(
                    "protocol ALPN {:?} uses a reserved namespace",
                    String::from_utf8_lossy(alpn)
                ),
            });
        }
        let mut handlers = self.handlers.lock().unwrap_or_else(PoisonError::into_inner);
        if handlers.contains_key(alpn) {
            return Err(HostError::Other(format!(
                "protocol ALPN {:?} is already registered",
                String::from_utf8_lossy(alpn)
            )));
        }
        handlers.insert(alpn.to_vec(), (owner.to_owned(), handler));
        Ok(())
    }

    fn handler(&self, alpn: &[u8]) -> Option<Arc<dyn ProtocolHandler>> {
        self.handlers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(alpn)
            .map(|(_, handler)| Arc::clone(handler))
    }

    fn unregister_owner(&self, owner: &str) -> Vec<Vec<u8>> {
        let mut handlers = self.handlers.lock().unwrap_or_else(PoisonError::into_inner);
        let removed: Vec<Vec<u8>> = handlers
            .iter()
            .filter(|(_, (registered_owner, _))| registered_owner == owner)
            .map(|(alpn, (_, _))| alpn.clone())
            .collect();
        for alpn in &removed {
            handlers.remove(alpn);
        }
        removed
    }
}

/// Root object for one running Mist instance.
///
/// The runtime owns one Iroh endpoint, the paired-device registry, the pairing
/// service, and the extensions attached through [`MistRuntime::attach_extension`].
pub struct MistRuntime {
    session: Arc<Session>,
    devices: Arc<dyn DeviceManager>,
    pairing: Arc<dyn Pairing>,
    host: Arc<dyn Host>,
    extensions: StdMutex<Vec<Arc<dyn Extension>>>,
    operation_lock: Mutex<()>,
}

impl std::fmt::Debug for MistRuntime {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("MistRuntime")
            .field("endpoint_id", &self.endpoint_id())
            .finish_non_exhaustive()
    }
}

impl MistRuntime {
    #[allow(clippy::too_many_arguments)]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_endpoint(
        endpoint: Endpoint,
        app_id: &str,
        device_info: &DeviceInfo,
        store: Arc<dyn StateStore>,
        local_addresses: tokio::sync::watch::Receiver<Option<PublishedAddresses>>,
        secrets: Arc<dyn SecretStore>,
        executor: Handle,
    ) -> Result<Arc<Self>, StoreError> {
        let lifecycle = Lifecycle::new();
        let session = Session::new(
            endpoint,
            app_id,
            device_info,
            store,
            local_addresses,
            secrets,
            executor,
            Arc::clone(&lifecycle),
        )?;
        session.start();
        let pairing = Arc::new(IrohPairing::new(Arc::clone(&session)));
        let devices: Arc<dyn DeviceManager> =
            Arc::new(RuntimeDeviceManager::new(Arc::clone(&session)));
        let host: Arc<dyn Host> = Arc::new(host_impl::RuntimeHost::new(
            Arc::clone(&session),
            Arc::clone(&devices),
        ));
        Ok(Arc::new(Self {
            session,
            devices,
            pairing,
            host,
            extensions: StdMutex::new(Vec::new()),
            operation_lock: Mutex::new(()),
        }))
    }

    /// Returns the embedding application identifier from [`mist_sdk::AppConfig`].
    pub fn app_id(&self) -> String {
        self.session.app_id().to_owned()
    }

    /// Returns the stable local endpoint identifier.
    pub fn endpoint_id(&self) -> String {
        self.session.endpoint().id().to_string()
    }

    /// Returns the paired-device manager.
    pub fn device_manager(&self) -> Arc<dyn DeviceManager> {
        Arc::clone(&self.devices)
    }

    /// Returns the pairing service.
    pub fn pairing(&self) -> Arc<dyn Pairing> {
        Arc::clone(&self.pairing)
    }

    /// Returns the extension host facade.
    pub fn host(&self) -> Arc<dyn Host> {
        Arc::clone(&self.host)
    }

    /// Attaches an extension, allowing it to register channels and protocols.
    ///
    /// # Errors
    ///
    /// Returns [`HostError::Closed`] when shutdown has started,
    /// [`HostError::InvalidDescriptor`] when the extension descriptor is
    /// invalid or conflicts, [`HostError::AlreadyAttached`] for duplicate ids,
    /// or any error from [`Extension::attach`].
    pub async fn attach_extension(&self, extension: Arc<dyn Extension>) -> Result<(), HostError> {
        let _guard = self.operation_lock.lock().await;
        self.session.lifecycle().check_running()?;
        let descriptor = extension.descriptor();
        let existing: Vec<_> = self
            .extensions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|existing| existing.descriptor())
            .collect();
        if existing.iter().any(|other| other.id == descriptor.id) {
            return Err(HostError::AlreadyAttached {
                name: descriptor.id,
            });
        }
        mist_sdk::validate_descriptor(&descriptor, &existing).map_err(|error| {
            HostError::InvalidDescriptor {
                name: error.name,
                reason: error.reason,
            }
        })?;
        let id = descriptor.id;
        let scoped_host: Arc<dyn Host> = Arc::new(host_impl::ExtensionHost::new(
            Arc::clone(&self.host),
            Arc::clone(&self.session),
            id.clone(),
        ));
        if let Err(error) = extension.attach(scoped_host).await {
            self.session.unregister_owner(&id);
            let _ = extension.shutdown().await;
            return Err(error);
        }
        self.extensions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(extension);
        Ok(())
    }

    /// Shuts down attached extensions in reverse order and closes the local
    /// endpoint. Idempotent once the runtime is closed.
    ///
    /// # Errors
    ///
    /// Returns [`ShutdownError::Extension`] with every extension failure when
    /// one or more extensions could not release resources. Shutdown still
    /// continues for the remaining extensions and the endpoint.
    pub async fn shutdown(&self) -> Result<(), ShutdownError> {
        let _guard = self.operation_lock.lock().await;
        if self.session.lifecycle().state() == LifecycleState::Closed {
            return Ok(());
        }
        self.session.lifecycle().begin_shutdown();
        self.pairing.cancel();
        self.session.close().await;
        let extensions = self
            .extensions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut failures = Vec::new();
        for extension in extensions.into_iter().rev() {
            let id = extension.id();
            self.session.unregister_owner(&id);
            if let Err(error) = extension.shutdown().await {
                failures.push(format!("{id}: {error}"));
            }
        }
        self.session.lifecycle().mark_closed();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(ShutdownError::Extension {
                reason: failures.join("; "),
            })
        }
    }

    /// Returns the Iroh endpoint owned by this runtime.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn endpoint(&self) -> &Endpoint {
        self.session.endpoint()
    }

    /// Returns any active connection, primarily for low-level diagnostics.
    #[must_use]
    #[cfg(test)]
    pub(crate) fn connection(&self) -> Option<Connection> {
        use std::str::FromStr as _;
        self.session
            .devices
            .devices()
            .into_iter()
            .find_map(|device| {
                EndpointId::from_str(&device.endpoint_id)
                    .ok()
                    .and_then(|id| self.session.devices.connection(id))
            })
    }
}
