use std::collections::HashMap;
use std::env;
use std::error::Error;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use futures_util::StreamExt;
use mist_app_contract::{
    ClipboardContent, ConnectionTransport, DeviceStatus, ManagedDevice, MediaCommand, MistApp,
    Notification, NotificationAction, NotificationImage, NotificationKind,
};
use mist_core::host::MistFactory;
use mist_linux::clipboard::{LocalClipboardProvider, WaylandClipboard};
use mist_linux::media::{MprisMedia, MprisPublisher};
use mist_linux::{BUS_NAME, CapabilityRow, DeviceRow, MediaRow, OBJECT_PATH, local_device_info};
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use zbus::message::Type;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::OwnedValue;
use zbus::{Connection, MessageStream};

static NOTIFICATION_ID: AtomicU64 = AtomicU64::new(1);

type NotifyBody = (
    String,
    u32,
    String,
    String,
    String,
    Vec<String>,
    HashMap<String, OwnedValue>,
    i32,
);

#[derive(Debug)]
struct MistDbus {
    runtime: Arc<dyn MistApp>,
    connection: Connection,
    pairing_task: Mutex<Option<JoinHandle<()>>>,
    shutdown: watch::Sender<bool>,
}

impl MistDbus {
    fn new(
        runtime: Arc<dyn MistApp>,
        connection: Connection,
        shutdown: watch::Sender<bool>,
    ) -> Self {
        Self {
            runtime,
            connection,
            pairing_task: Mutex::new(None),
            shutdown,
        }
    }
}

#[zbus::interface(name = "io.github.vafu.Mist1")]
impl MistDbus {
    #[zbus(property(emits_changed_signal = "const"), name = "EndpointId")]
    fn endpoint_id(&self) -> String {
        self.runtime.endpoint_id()
    }

    #[zbus(property, name = "Devices")]
    fn devices(&self) -> Vec<DeviceRow> {
        self.runtime
            .device_manager()
            .list()
            .iter()
            .map(device_row)
            .collect()
    }

    #[zbus(property, name = "MediaPlayers")]
    fn media_players(&self) -> Vec<MediaRow> {
        self.runtime
            .media()
            .list()
            .into_iter()
            .map(media_row)
            .collect()
    }

    async fn media_command(&self, player_id: &str, command: &str) -> zbus::fdo::Result<()> {
        let command = parse_media_command(command).ok_or_else(|| {
            zbus::fdo::Error::InvalidArgs(format!("unknown media command {command}"))
        })?;
        self.runtime
            .media()
            .command(player_id.to_owned(), command)
            .await
            .map_err(fdo_error)
    }

    #[zbus(property, name = "Connected")]
    fn connected(&self) -> bool {
        self.runtime
            .device_manager()
            .list()
            .iter()
            .any(|device| device.status == DeviceStatus::Connected)
    }

    #[zbus(property, name = "Capabilities")]
    fn capabilities(&self) -> Vec<CapabilityRow> {
        let capabilities = self.runtime.capabilities();
        let mut rows = capabilities
            .local()
            .into_iter()
            .map(|local| {
                let state = if local.enabled { "enabled" } else { "disabled" };
                (
                    String::new(),
                    local.capability.id().to_owned(),
                    state.to_owned(),
                    state.to_owned(),
                    state.to_owned(),
                    state.to_owned(),
                )
            })
            .collect::<Vec<_>>();
        for peer in capabilities.peers() {
            rows.extend(capability_rows(&peer));
        }
        rows
    }

    fn set_local_capability(&self, capability: &str, enabled: bool) -> zbus::fdo::Result<()> {
        let capability = parse_capability(capability)?;
        self.runtime
            .capabilities()
            .set_local(capability, enabled)
            .map_err(fdo_error)
    }

    fn set_peer_capability(
        &self,
        endpoint_id: &str,
        capability: &str,
        direction: &str,
        enabled: bool,
    ) -> zbus::fdo::Result<()> {
        let capability = parse_capability(capability)?;
        let direction = parse_direction(direction)?;
        self.runtime
            .capabilities()
            .set_preference(
                endpoint_id.to_owned(),
                capability,
                direction,
                if enabled {
                    mist_app_contract::CapabilityState::Enabled
                } else {
                    mist_app_contract::CapabilityState::Disabled
                },
            )
            .map_err(fdo_error)
    }

    async fn start_pairing(&self) -> zbus::fdo::Result<String> {
        let mut task = self.pairing_task.lock().await;
        if task.as_ref().is_some_and(|task| !task.is_finished()) {
            return Err(zbus::fdo::Error::Failed(
                "a pairing offer is already active".to_owned(),
            ));
        }

        let pairing = self.runtime.pairing();
        let offer = pairing.initiate().map_err(fdo_error)?;
        let emitter = SignalEmitter::new(&self.connection, OBJECT_PATH)
            .map_err(fdo_error)?
            .to_owned();
        *task = Some(tokio::spawn(async move {
            if let Err(error) = pairing.wait_for_peer().await {
                let _ = emitter.pairing_failed(&error.to_string()).await;
            }
        }));
        Ok(offer.encoded)
    }

    fn cancel_pairing(&self) {
        self.runtime.pairing().cancel();
    }

    fn select_device(&self, endpoint_id: &str, selected: bool) -> zbus::fdo::Result<()> {
        self.runtime
            .device_manager()
            .select(endpoint_id.to_owned(), selected)
            .map_err(fdo_error)
    }

    async fn connect_device(&self, endpoint_id: &str) -> zbus::fdo::Result<()> {
        self.runtime
            .device_manager()
            .connect(endpoint_id.to_owned())
            .await
            .map_err(fdo_error)
    }

    fn disconnect_device(&self, endpoint_id: &str) -> zbus::fdo::Result<()> {
        self.runtime
            .device_manager()
            .disconnect(endpoint_id.to_owned())
            .map_err(fdo_error)
    }

    fn forget_device(&self, endpoint_id: &str) -> zbus::fdo::Result<()> {
        self.runtime
            .device_manager()
            .forget(endpoint_id.to_owned())
            .map_err(fdo_error)
    }

    async fn push_clipboard_text(&self, text: &str, targets: Vec<String>) -> zbus::fdo::Result<()> {
        self.runtime
            .clipboard()
            .push(
                ClipboardContent::Text {
                    text: text.to_owned(),
                },
                targets,
            )
            .await
            .map_err(fdo_error)
    }

    async fn push_clipboard_blob(
        &self,
        path: &str,
        mime_type: &str,
        targets: Vec<String>,
    ) -> zbus::fdo::Result<()> {
        self.runtime
            .clipboard()
            .push(
                ClipboardContent::Blob {
                    mime_type: mime_type.to_owned(),
                    path: path.to_owned(),
                },
                targets,
            )
            .await
            .map_err(fdo_error)
    }

    async fn share_file(&self, path: &str, targets: Vec<String>) -> zbus::fdo::Result<()> {
        self.runtime
            .files()
            .share(path.to_owned(), targets)
            .await
            .map_err(fdo_error)?;
        Ok(())
    }

    async fn push_notification(
        &self,
        title: &str,
        body: &str,
        image_path: &str,
        targets: Vec<String>,
    ) -> zbus::fdo::Result<()> {
        let image = (!image_path.is_empty()).then(|| NotificationImage {
            mime_type: guess_image_mime(image_path),
            path: image_path.to_owned(),
        });
        self.runtime
            .notification_channel()
            .push(
                Notification {
                    id: format!("linux:{}", NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed)),
                    application: "Mist CLI".to_owned(),
                    title: title.to_owned(),
                    body: body.to_owned(),
                    timestamp_ms: unix_millis(),
                    silent: false,
                    kind: NotificationKind::Message,
                    app_icon: None,
                    image,
                    actions: Vec::new(),
                },
                targets,
            )
            .await
            .map_err(fdo_error)
    }

    fn shutdown(&self) {
        self.shutdown.send_replace(true);
    }

    #[zbus(signal)]
    async fn device_changed(
        signal_emitter: &SignalEmitter<'_>,
        endpoint_id: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn notification_received(
        signal_emitter: &SignalEmitter<'_>,
        endpoint_id: &str,
        application: &str,
        title: &str,
        body: &str,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn pairing_failed(signal_emitter: &SignalEmitter<'_>, reason: &str) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn clipboard_received(
        signal_emitter: &SignalEmitter<'_>,
        endpoint_id: &str,
        mime_type: &str,
        text: &str,
        path: &str,
    ) -> zbus::Result<()>;
}

#[tokio::main]
async fn main() {
    if let Err(error) = run().await {
        eprintln!("mistd: {error}");
        std::process::exit(1);
    }
}

async fn run() -> Result<(), Box<dyn Error + Send + Sync>> {
    let mpris = MprisMedia::new().await.ok();
    let mut factory = MistFactory::new(state_directory()?, local_device_info())?.platform_secrets();
    if let Some(mpris) = mpris.as_ref() {
        factory = factory.media(mpris.clone());
    }
    let runtime = factory.create().await?;
    let connection = Connection::session().await?;
    connection.request_name(BUS_NAME).await?;
    let (shutdown, mut shutdown_rx) = watch::channel(false);
    connection
        .object_server()
        .at(
            OBJECT_PATH,
            MistDbus::new(Arc::clone(&runtime), connection.clone(), shutdown),
        )
        .await?;

    let mut device_events = tokio::spawn(forward_device_events(
        connection.clone(),
        Arc::clone(&runtime),
    ));
    let action_origins: ActionOrigins = Arc::new(Mutex::new(HashMap::new()));
    let pending_notify: PendingNotify = Arc::new(Mutex::new(HashMap::new()));
    let mut incoming_notifications = tokio::spawn(forward_incoming_notifications(
        connection.clone(),
        Arc::clone(&runtime),
        Arc::clone(&action_origins),
    ));
    let mut monitored_notifications = tokio::spawn(monitor_desktop_notifications(
        connection.clone(),
        Arc::clone(&runtime),
        Arc::clone(&action_origins),
        Arc::clone(&pending_notify),
    ));
    let mut activated_notifications = tokio::spawn(forward_activated_notifications(
        connection.clone(),
        Arc::clone(&runtime),
        Arc::clone(&action_origins),
    ));
    let mut consumed_notifications = tokio::spawn(forward_consumed_notifications(
        connection.clone(),
        Arc::clone(&runtime),
        Arc::clone(&action_origins),
    ));
    let local_clipboard: Arc<dyn LocalClipboardProvider> =
        Arc::new(WaylandClipboard::new(state_directory()?.join("clipboard")));
    let mut incoming_clipboard = tokio::spawn(forward_incoming_clipboard(
        connection.clone(),
        Arc::clone(&runtime),
        Arc::clone(&local_clipboard),
    ));
    let mut local_clipboard_changes =
        tokio::spawn(watch_local_clipboard(Arc::clone(&runtime), local_clipboard));
    let mut published_media = tokio::spawn(publish_remote_media(
        connection.clone(),
        Arc::clone(&runtime),
    ));
    let mut incoming_files = tokio::spawn(accept_incoming_files(Arc::clone(&runtime)));

    println!("mistd ready on {BUS_NAME} ({})", runtime.endpoint_id());
    tokio::select! {
        result = tokio::signal::ctrl_c() => result?,
        changed = shutdown_rx.changed() => {
            changed?;
        }
        result = &mut device_events => result??,
        result = &mut incoming_notifications => result??,
        result = &mut monitored_notifications => result??,
        result = &mut activated_notifications => result??,
        result = &mut consumed_notifications => result??,
        result = &mut incoming_clipboard => result??,
        result = &mut local_clipboard_changes => result??,
        result = &mut published_media => result??,
        result = &mut incoming_files => result??,
    }

    device_events.abort();
    incoming_notifications.abort();
    monitored_notifications.abort();
    activated_notifications.abort();
    consumed_notifications.abort();
    incoming_clipboard.abort();
    local_clipboard_changes.abort();
    published_media.abort();
    incoming_files.abort();
    runtime.shutdown().await;
    Ok(())
}

/// Accepts every file offered by a trusted peer into the configured inbox.
async fn accept_incoming_files(
    runtime: Arc<dyn MistApp>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let files = runtime.files();
    let offers = files.subscribe();
    loop {
        let offer = offers.next().await?;
        match files.accept(offer.clone()).await {
            Ok(path) => println!("mistd: received {} at {path}", offer.name),
            Err(error) => eprintln!("mistd: could not accept {}: {error}", offer.name),
        }
    }
}

async fn forward_device_events(
    connection: Connection,
    runtime: Arc<dyn MistApp>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let events = runtime.device_manager().subscribe();
    loop {
        let event = events.next().await?;
        let interface = connection
            .object_server()
            .interface::<_, MistDbus>(OBJECT_PATH)
            .await?;
        interface.device_changed(&event.device.endpoint_id).await?;
        let emitter = interface.signal_emitter();
        let api = interface.get().await;
        api.devices_changed(emitter).await?;
        api.connected_changed(emitter).await?;
    }
}

/// Maps a desktop notification id back to the device and notification that
/// produced it, so `ActionInvoked` can be routed home.
type ActionOrigins = Arc<Mutex<HashMap<u32, (String, String, Vec<String>)>>>;

/// Correlates our own outbound `Notify` calls with the notification id the
/// desktop server assigned, so actions arriving from peers can be routed back.
type PendingNotify = Arc<Mutex<HashMap<u32, (String, String, Vec<String>)>>>;

/// How many desktop notifications keep their action mapping.
const MAX_TRACKED_DESKTOP_NOTIFICATIONS: usize = 256;

/// The standard desktop notification bus name.
const NOTIFICATIONS_BUS_NAME: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_OBJECT_PATH: &str = "/org/freedesktop/Notifications";

/// Vendor interface that can invoke an action on a notification it is showing.
///
/// The freedesktop notification spec delivers `ActionInvoked` from the server
/// to the posting application, but has no method for a client to trigger an
/// action. Delivering a tap that happened on another device therefore needs a
/// server-side hook. Rsynapse provides one; servers that do not expose it still
/// receive and show notifications, and only remote action taps are unavailable.
const NOTIFICATION_INVOKE_INTERFACE: &str = "org.rsynapse.Notifications1";

/// Whether the notification server exposes an action-invoking method.
///
/// Probed by introspection so mistd degrades instead of failing when paired
/// with a server that only implements the freedesktop spec.
async fn notification_server_can_invoke(connection: &Connection) -> bool {
    let Ok(reply) = connection
        .call_method(
            Some(NOTIFICATIONS_BUS_NAME),
            NOTIFICATIONS_OBJECT_PATH,
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &(),
        )
        .await
    else {
        return false;
    };
    reply.body().deserialize::<String>().is_ok_and(|xml| {
        xml.contains(NOTIFICATION_INVOKE_INTERFACE) && xml.contains("InvokeAction")
    })
}

async fn forward_incoming_notifications(
    connection: Connection,
    runtime: Arc<dyn MistApp>,
    origins: ActionOrigins,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let notifications = runtime.notification_channel().subscribe();
    loop {
        let received = notifications.next().await?;
        // A notification may be updated by re-posting it with the same id.
        // Reuse the desktop id the server already assigned so the update
        // replaces the existing popup instead of stacking a new one.
        let existing_desktop_id = {
            let origins = origins.lock().await;
            desktop_id_for_source(
                &origins,
                &received.source_endpoint_id,
                &received.notification.id,
            )
        };
        let desktop_id = match show_desktop_notification(
            &connection,
            &received.source_device.display_name,
            &received.notification,
            existing_desktop_id,
        )
        .await
        {
            Ok(desktop_id) => desktop_id,
            Err(error) => {
                eprintln!(
                    "mistd: could not show notification {} from {}: {error}",
                    received.notification.id, received.source_endpoint_id
                );
                continue;
            }
        };
        // Every incoming notification is tracked so that dismissing it locally
        // can be reported back, not only the ones with action buttons.
        {
            let mut origins = origins.lock().await;
            track_desktop_origin(
                &mut origins,
                desktop_id,
                (
                    received.source_endpoint_id.clone(),
                    received.notification.id.clone(),
                    received
                        .notification
                        .actions
                        .iter()
                        .map(|action| action.id.clone())
                        .collect(),
                ),
            );
        }
        let interface = connection
            .object_server()
            .interface::<_, MistDbus>(OBJECT_PATH)
            .await?;
        interface
            .notification_received(
                &received.source_endpoint_id,
                &received.notification.application,
                &received.notification.title,
                &received.notification.body,
            )
            .await?;
    }
}

/// Finds the desktop notification showing a source notification.
fn desktop_id_for_source(
    origins: &HashMap<u32, (String, String, Vec<String>)>,
    endpoint_id: &str,
    notification_id: &str,
) -> Option<u32> {
    origins.iter().find_map(|(desktop_id, origin)| {
        (origin.0 == endpoint_id && origin.1 == notification_id).then_some(*desktop_id)
    })
}

/// Records the desktop id for a source notification, replacing any previous
/// desktop id for the same source notification.
fn track_desktop_origin(
    origins: &mut HashMap<u32, (String, String, Vec<String>)>,
    desktop_id: u32,
    origin: (String, String, Vec<String>),
) {
    origins.retain(|existing_desktop_id, existing| {
        *existing_desktop_id == desktop_id || existing.0 != origin.0 || existing.1 != origin.1
    });
    if origins.len() >= MAX_TRACKED_DESKTOP_NOTIFICATIONS {
        origins.clear();
    }
    origins.insert(desktop_id, origin);
}

/// Resolves the source notification id for a desktop `Notify` that replaces
/// an existing notification.
fn source_id_for_replacement(
    origins: &HashMap<u32, (String, String, Vec<String>)>,
    replaces_id: u32,
) -> Option<String> {
    if replaces_id == 0 {
        return None;
    }
    origins
        .get(&replaces_id)
        .map(|(_, notification_id, _)| notification_id.clone())
}

/// Delivers actions activated on a remote copy of a locally shown notification.
///
/// `ActionInvoked` is only accepted from the notification server's own
/// connection, so the server has to run the action on our behalf through its
/// invoke hook. When the server has no such hook (it only implements the
/// freedesktop spec) the notification is closed instead: the tap does not reach
/// the application, but nothing is left stuck on screen.
async fn forward_activated_notifications(
    connection: Connection,
    runtime: Arc<dyn MistApp>,
    origins: ActionOrigins,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    if !notification_server_can_invoke(&connection).await {
        eprintln!(
            "mistd: notification server lacks {NOTIFICATION_INVOKE_INTERFACE}.InvokeAction; \
             remote action taps will close notifications without reaching the application"
        );
    }
    let activations = runtime.notification_channel().subscribe_activations();
    loop {
        let activation = activations.next().await?;
        let desktop_id = {
            let origins = origins.lock().await;
            origins.iter().find_map(|(desktop_id, origin)| {
                (origin.1 == activation.notification_id).then_some(*desktop_id)
            })
        };
        let Some(desktop_id) = desktop_id else {
            continue;
        };
        origins.lock().await.remove(&desktop_id);
        let invoked = connection
            .call_method(
                Some(NOTIFICATIONS_BUS_NAME),
                NOTIFICATIONS_OBJECT_PATH,
                Some(NOTIFICATION_INVOKE_INTERFACE),
                "InvokeAction",
                &(desktop_id, activation.action_id.as_str()),
            )
            .await;
        if let Err(error) = invoked {
            eprintln!("mistd: could not invoke notification action: {error}");
            // Fall back to closing, so a tap on an unsupported server at least
            // clears the notification.
            let _ = connection
                .call_method(
                    Some(NOTIFICATIONS_BUS_NAME),
                    NOTIFICATIONS_OBJECT_PATH,
                    Some(NOTIFICATIONS_BUS_NAME),
                    "CloseNotification",
                    &(desktop_id,),
                )
                .await;
        }
    }
}

/// Closes local desktop notifications that a peer consumed.
async fn forward_consumed_notifications(
    connection: Connection,
    runtime: Arc<dyn MistApp>,
    origins: ActionOrigins,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let consumed = runtime.notification_channel().subscribe_consumed();
    loop {
        let consumed = consumed.next().await?;
        let desktop_id = {
            let origins = origins.lock().await;
            origins.iter().find_map(|(desktop_id, origin)| {
                (origin.1 == consumed.notification_id).then_some(*desktop_id)
            })
        };
        let Some(desktop_id) = desktop_id else {
            continue;
        };
        origins.lock().await.remove(&desktop_id);
        if let Err(error) = connection
            .call_method(
                Some("org.freedesktop.Notifications"),
                "/org/freedesktop/Notifications",
                Some("org.freedesktop.Notifications"),
                "CloseNotification",
                &(desktop_id,),
            )
            .await
        {
            eprintln!("mistd: could not close consumed notification: {error}");
        }
    }
}

/// Resolves an `image-path` style hint (URI or file path) into a local image.
fn hint_image(hints: &HashMap<String, OwnedValue>, key: &str) -> Option<NotificationImage> {
    let value = hints.get(key)?;
    let raw = <&str>::try_from(value).ok()?;
    let path = raw.strip_prefix("file://").unwrap_or(raw);
    let path = PathBuf::from(percent_decode(path));
    attach_image(&path, key.contains("icon")).or_else(|| theme_icon(raw))
}

fn file_icon(app_icon: &str) -> Option<NotificationImage> {
    if app_icon.is_empty() {
        return None;
    }
    let path = app_icon.strip_prefix("file://").unwrap_or(app_icon);
    let path = PathBuf::from(percent_decode(path));
    attach_image(&path, true).or_else(|| theme_icon(app_icon))
}

/// Resolves a freedesktop icon name through the XDG icon theme directories.
///
/// `app_icon` is usually a themed name such as `com.mitchellh.ghostty`, not a
/// path, so it must be looked up in the installed hicolor tree.
/// Resolves the `desktop-entry` hint, the usual app identity for `GNotification`
/// senders such as Ghostty, which leave `app_icon` empty.
fn desktop_entry_icon(hints: &HashMap<String, OwnedValue>) -> Option<NotificationImage> {
    let value = hints.get("desktop-entry")?;
    theme_icon(<&str>::try_from(value).ok()?)
}

fn theme_icon(name: &str) -> Option<NotificationImage> {
    const SIZES: [&str; 6] = ["512x512", "256x256", "128x128", "64x64", "48x48", "32x32"];

    let name = name.trim();
    if name.is_empty() || name.contains('/') {
        return None;
    }
    let mut roots = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data_home).join("icons"));
    } else if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/icons"));
    }
    for entry in std::env::var_os("XDG_DATA_DIRS")
        .map_or_else(
            || "/usr/local/share:/usr/share".to_owned(),
            |dirs| dirs.to_string_lossy().into_owned(),
        )
        .split(':')
    {
        if !entry.is_empty() {
            roots.push(PathBuf::from(entry).join("icons"));
        }
    }
    roots.push(PathBuf::from("/usr/share/pixmaps"));
    for root in roots {
        for size in SIZES {
            for extension in ["png", "svg"] {
                let candidate = root
                    .join("hicolor")
                    .join(size)
                    .join("apps")
                    .join(format!("{name}.{extension}"));
                if let Some(image) = attach_image(&candidate, true) {
                    return Some(image);
                }
            }
        }
        for extension in ["png", "svg"] {
            let candidate = root.join(format!("{name}.{extension}"));
            if let Some(image) = attach_image(&candidate, true) {
                return Some(image);
            }
        }
    }
    None
}

fn attach_image(path: &std::path::Path, small: bool) -> Option<NotificationImage> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    let mime_type = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "svg" => "image/svg+xml",
        _ => return None,
    };
    if !path.is_file() {
        return None;
    }
    let _ = small;
    Some(NotificationImage {
        mime_type: mime_type.to_owned(),
        path: path.to_string_lossy().into_owned(),
    })
}

/// Parses freedesktop action pairs into actions.
///
/// The wire format is a flat `[id, label, id, label, ...]` list. The synthetic
/// `default` action is dropped because it represents a body click rather than a
/// button.
fn parse_notify_actions(raw: &[String]) -> Vec<NotificationAction> {
    raw.chunks_exact(2)
        .filter(|pair| pair[0] != "default")
        .map(|pair| NotificationAction {
            id: pair[0].clone(),
            label: pair[1].clone(),
        })
        .collect()
}

/// Why a sender itself considers a notification quiet enough to keep on this
/// device only.
///
/// The freedesktop spec has no event for a suppressed notification: applications
/// such as Slack simply never call `Notify` while their window is focused, so
/// there is nothing to observe and nothing to forward. What a sender can declare
/// is that a notification it did post is quiet (`suppress-sound`), low priority
/// (`urgency` 0) or ephemeral (`transient`). Relaying those would alert a phone
/// for something the desktop deliberately did not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum QuietHint {
    SuppressSound,
    LowUrgency,
    Transient,
}

impl QuietHint {
    fn description(self) -> &'static str {
        match self {
            Self::SuppressSound => "silent",
            Self::LowUrgency => "low-urgency",
            Self::Transient => "transient",
        }
    }
}

fn quiet_hint(hints: &HashMap<String, OwnedValue>) -> Option<QuietHint> {
    if hint_bool(hints, "suppress-sound") {
        return Some(QuietHint::SuppressSound);
    }
    if hint_integer(hints, "urgency") == Some(0) {
        return Some(QuietHint::LowUrgency);
    }
    if hint_bool(hints, "transient") {
        return Some(QuietHint::Transient);
    }
    None
}

fn hint_bool(hints: &HashMap<String, OwnedValue>, key: &str) -> bool {
    hints
        .get(key)
        .and_then(|value| bool::try_from(value).ok())
        .unwrap_or(false)
}

/// Reads an integer hint, which senders pack as whatever width they like.
fn hint_integer(hints: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
    let value = hints.get(key)?;
    u8::try_from(value)
        .map(u32::from)
        .or_else(|_| u32::try_from(value))
        .ok()
}

fn guess_image_mime(path: &str) -> String {
    match std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "image/jpeg".to_owned(),
        Some("webp") => "image/webp".to_owned(),
        Some("gif") => "image/gif".to_owned(),
        _ => "image/png".to_owned(),
    }
}

fn percent_decode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap_or_default();
            if let Ok(byte) = u8::from_str_radix(hex, 16) {
                out.push(byte as char);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index] as char);
        index += 1;
    }
    out
}

/// Routes a desktop `ActionInvoked` signal back to the owning device.
///
/// Activating an action consumes the notification, so the owning device is
/// told to clear its copy as well.
async fn handle_action_invoked(
    runtime: &Arc<dyn MistApp>,
    action_origins: &ActionOrigins,
    message: &zbus::Message,
) {
    let Ok((desktop_id, key)) = message.body().deserialize::<(u32, String)>() else {
        return;
    };
    // `default` is the synthetic action sent when the user clicks the body of
    // a notification that has no buttons, or the body of one that does. It has
    // no counterpart on the owning device, so it only consumes the notification.
    let is_body_click = key == "default";
    let Some((endpoint_id, notification_id, actions)) =
        action_origins.lock().await.get(&desktop_id).cloned()
    else {
        return;
    };
    if !is_body_click && !actions.contains(&key) {
        return;
    }
    action_origins.lock().await.remove(&desktop_id);
    if !is_body_click
        && let Err(error) = runtime
            .notification_channel()
            .activate(endpoint_id.clone(), notification_id.clone(), key)
            .await
    {
        eprintln!("mistd: could not deliver notification action: {error}");
    }
    if let Err(error) = runtime
        .notification_channel()
        .consume(endpoint_id, notification_id)
        .await
    {
        eprintln!("mistd: could not report consumed notification: {error}");
    }
}

/// Routes a desktop `NotificationClosed` signal back to the owning device.
async fn handle_notification_closed(
    runtime: &Arc<dyn MistApp>,
    action_origins: &ActionOrigins,
    message: &zbus::Message,
) {
    let Ok((desktop_id, reason)) = message.body().deserialize::<(u32, u32)>() else {
        return;
    };
    // 1 = expired, 2 = dismissed by the user, 3 = closed by a CloseNotification
    // call. Only an explicit dismissal means the user is done with it; the
    // programmatic close we issue ourselves must not bounce back.
    if reason != 2 {
        return;
    }
    let Some((endpoint_id, notification_id, _actions)) =
        action_origins.lock().await.remove(&desktop_id)
    else {
        return;
    };
    if let Err(error) = runtime
        .notification_channel()
        .consume(endpoint_id, notification_id)
        .await
    {
        eprintln!("mistd: could not report consumed notification: {error}");
    }
}

async fn show_desktop_notification(
    connection: &Connection,
    device_name: &str,
    notification: &Notification,
    replaces_id: Option<u32>,
) -> zbus::Result<u32> {
    let mut actions: Vec<&str> = Vec::with_capacity(notification.actions.len() * 2);
    for action in &notification.actions {
        actions.push(&action.id);
        actions.push(&action.label);
    }
    if notification.actions.is_empty() {
        actions.push("default");
        actions.push("Open");
    }
    let mut hints: HashMap<&str, OwnedValue> = HashMap::new();
    for path in [
        notification.app_icon.as_ref().map(|icon| &icon.path),
        notification.image.as_ref().map(|image| &image.path),
    ]
    .into_iter()
    .flatten()
    {
        if let Ok(value) =
            OwnedValue::try_from(zbus::zvariant::Value::from(format!("file://{path}")))
        {
            hints.insert("image-path", value);
        }
    }
    let replaces_id = replaces_id.unwrap_or(0);
    connection
        .call_method(
            Some("org.freedesktop.Notifications"),
            "/org/freedesktop/Notifications",
            Some("org.freedesktop.Notifications"),
            "Notify",
            &(
                format!("{} · {device_name}", notification.application),
                replaces_id,
                "dialog-information",
                &notification.title,
                &notification.body,
                actions,
                hints,
                -1_i32,
            ),
        )
        .await?
        .body()
        .deserialize::<u32>()
}

/// Watches desktop notifications and their action activations.
///
/// D-Bus allows one monitor per connection, so a single connection carries both
/// rules and dispatches on the member name.
async fn monitor_desktop_notifications(
    daemon_connection: Connection,
    runtime: Arc<dyn MistApp>,
    action_origins: ActionOrigins,
    pending_notify: PendingNotify,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let monitor = Connection::session().await?;
    let rules = [
        "type='method_call',path='/org/freedesktop/Notifications',interface='org.freedesktop.Notifications',member='Notify'",
        "type='signal',interface='org.freedesktop.Notifications',member='ActionInvoked'",
        "type='signal',interface='org.freedesktop.Notifications',member='NotificationClosed'",
        // Notify replies carry the desktop notification id. Monitors only see
        // messages matching a rule, and a method return matches none of the
        // above, so it needs its own.
        "type='method_return',sender='org.freedesktop.Notifications'",
    ];
    monitor
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus.Monitoring"),
            "BecomeMonitor",
            &(&rules[..], 0_u32),
        )
        .await?;

    let daemon_name = daemon_connection
        .unique_name()
        .map(ToString::to_string)
        .unwrap_or_default();
    // Serial numbers are per connection, so replies are only accepted from the
    // notification server itself.
    // Resolved on the daemon connection: a monitor connection is passive and
    // cannot issue method calls.
    let server_name = daemon_connection
        .call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetNameOwner",
            &("org.freedesktop.Notifications",),
        )
        .await
        .ok()
        .and_then(|reply| reply.body().deserialize::<String>().ok());
    let mut messages = MessageStream::from(monitor);
    while let Some(message) = messages.next().await {
        let message = message?;
        if message.header().message_type() == Type::MethodReturn {
            let from_server = server_name.as_deref().is_some_and(|server| {
                message
                    .header()
                    .sender()
                    .is_some_and(|sender| sender.as_str() == server)
            });
            // A reply to our own `Notify` call carries the desktop id.
            if let (true, Some(reply_to)) = (from_server, message.header().reply_serial()) {
                let assigned = message.body().deserialize::<u32>().ok();
                let origin = pending_notify.lock().await.remove(&reply_to.get());
                if let (Some(desktop_id), Some(origin)) = (assigned, origin) {
                    let mut origins = action_origins.lock().await;
                    track_desktop_origin(&mut origins, desktop_id, origin);
                }
            }
            continue;
        }
        if message
            .header()
            .sender()
            .is_some_and(|sender| sender.as_str() == daemon_name)
        {
            continue;
        }
        if message
            .header()
            .member()
            .is_some_and(|member| member.as_str() == "ActionInvoked")
        {
            handle_action_invoked(&runtime, &action_origins, &message).await;
            continue;
        }
        if message
            .header()
            .member()
            .is_some_and(|member| member.as_str() == "NotificationClosed")
        {
            handle_notification_closed(&runtime, &action_origins, &message).await;
            continue;
        }
        forward_desktop_notification(&message, &runtime, &action_origins, &pending_notify).await;
    }
    Ok(())
}

/// Forwards one local desktop `Notify` call to the paired devices.
///
/// The outbound call is recorded so the server's reply, which carries the
/// desktop notification id, can be matched back to the notification. Without
/// that mapping, actions arriving from peers cannot be routed home.
async fn forward_desktop_notification(
    message: &zbus::Message,
    runtime: &Arc<dyn MistApp>,
    action_origins: &ActionOrigins,
    pending_notify: &PendingNotify,
) {
    let Ok((application, replaces_id, app_icon, title, body, raw_actions, hints, _)) =
        message.body().deserialize::<NotifyBody>()
    else {
        return;
    };
    if let Some(quiet) = quiet_hint(&hints) {
        eprintln!(
            "mistd: not relaying {} notification {title:?} from {application}",
            quiet.description()
        );
        return;
    }
    // The desktop server signals an update through the `replaces_id` argument.
    // Reuse the id we assigned to the original call so paired devices treat it
    // as an update too, rather than as a new notification.
    let existing_id = {
        let origins = action_origins.lock().await;
        source_id_for_replacement(&origins, replaces_id)
    };
    let icon = hint_image(&hints, "image-path")
        .or_else(|| hint_image(&hints, "image_path"))
        .or_else(|| hint_image(&hints, "app_icon"))
        .or_else(|| file_icon(&app_icon))
        .or_else(|| desktop_entry_icon(&hints));
    let image = hint_image(&hints, "image-data").or_else(|| hint_image(&hints, "image_data"));
    let notification = Notification {
        id: existing_id.unwrap_or_else(|| {
            format!("linux:{}", NOTIFICATION_ID.fetch_add(1, Ordering::Relaxed))
        }),
        application,
        title,
        body,
        timestamp_ms: unix_millis(),
        silent: false,
        kind: NotificationKind::Message,
        app_icon: icon,
        image,
        actions: parse_notify_actions(&raw_actions),
    };
    let actions: Vec<String> = notification
        .actions
        .iter()
        .map(|action| action.id.clone())
        .collect();
    let notification_id = notification.id.clone();
    let serial = message.header().primary().serial_num();
    pending_notify.lock().await.insert(
        serial.get(),
        (runtime.endpoint_id(), notification_id, actions),
    );
    if let Err(error) = runtime
        .notification_channel()
        .push(notification, Vec::new())
        .await
    {
        pending_notify.lock().await.remove(&serial.get());
        eprintln!("mistd: could not forward desktop notification: {error}");
    }
}

/// Watches the native clipboard and schedules a send for each local change.
///
/// The watcher blocks on Wayland, so it runs on a blocking thread and forwards
/// content over a channel. Echoes are filtered by core using send origin.
async fn watch_local_clipboard(
    runtime: Arc<dyn MistApp>,
    provider: Arc<dyn LocalClipboardProvider>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let (changes, mut receiver) = tokio::sync::mpsc::channel(16);
    std::thread::Builder::new()
        .name("mist-clipboard-watch".to_owned())
        .spawn(move || {
            let Ok(mut watcher) = provider.watch() else {
                eprintln!("mistd: local clipboard watch unavailable");
                return;
            };
            loop {
                match watcher.next() {
                    Ok(Some(content)) => {
                        if changes.blocking_send(content).is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(error) => {
                        eprintln!("mistd: local clipboard watch stopped: {error}");
                        return;
                    }
                }
            }
        })?;

    while let Some(content) = receiver.recv().await {
        if let Err(error) = runtime.clipboard().push(content, Vec::new()).await {
            eprintln!("mistd: could not forward local clipboard: {error}");
        }
    }
    Ok(())
}

async fn forward_incoming_clipboard(
    connection: Connection,
    runtime: Arc<dyn MistApp>,
    local_clipboard: Arc<dyn LocalClipboardProvider>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let clipboard = runtime.clipboard().subscribe();
    loop {
        let received = clipboard.next().await?;
        if let Err(error) = local_clipboard.apply(&received.content) {
            eprintln!("mistd: could not apply remote clipboard: {error}");
        }
        let (mime_type, text, path) = match &received.content {
            ClipboardContent::Text { text } => (
                "text/plain;charset=utf-8".to_owned(),
                text.clone(),
                String::new(),
            ),
            ClipboardContent::Blob { mime_type, path } => {
                (mime_type.clone(), String::new(), path.clone())
            }
        };
        let interface = connection
            .object_server()
            .interface::<_, MistDbus>(OBJECT_PATH)
            .await?;
        interface
            .clipboard_received(&received.source_endpoint_id, &mime_type, &text, &path)
            .await?;
    }
}

/// Exports remote players as local MPRIS players for desktop media controls.
async fn publish_remote_media(
    connection: Connection,
    runtime: Arc<dyn MistApp>,
) -> Result<(), Box<dyn Error + Send + Sync>> {
    let publisher = Arc::new(MprisPublisher::new(connection, runtime.media()));
    publisher.run().await;
    Ok(())
}

fn parse_media_command(command: &str) -> Option<MediaCommand> {
    Some(match command {
        "play" => MediaCommand::Play,
        "pause" => MediaCommand::Pause,
        "play-pause" => MediaCommand::PlayPause,
        "stop" => MediaCommand::Stop,
        "next" => MediaCommand::Next,
        "previous" => MediaCommand::Previous,
        _ => return None,
    })
}

fn parse_capability(capability: &str) -> zbus::fdo::Result<mist_app_contract::Capability> {
    match capability {
        "notifications" => Ok(mist_app_contract::Capability::Notifications),
        "clipboard" => Ok(mist_app_contract::Capability::Clipboard),
        "media" => Ok(mist_app_contract::Capability::Media),
        "files" => Ok(mist_app_contract::Capability::Files),
        _ => Err(zbus::fdo::Error::InvalidArgs(format!(
            "unknown capability {capability}"
        ))),
    }
}

fn parse_direction(direction: &str) -> zbus::fdo::Result<mist_app_contract::CapabilityDirection> {
    match direction {
        "outbound" => Ok(mist_app_contract::CapabilityDirection::Outbound),
        "inbound" => Ok(mist_app_contract::CapabilityDirection::Inbound),
        _ => Err(zbus::fdo::Error::InvalidArgs(format!(
            "unknown capability direction {direction}"
        ))),
    }
}

fn state_label(enabled: bool) -> String {
    if enabled { "enabled" } else { "disabled" }.to_owned()
}

fn capability_rows(peer: &mist_app_contract::PeerCapabilities) -> Vec<CapabilityRow> {
    peer.outbound
        .iter()
        .map(|preference| {
            let capability = preference.capability;
            let inbound = peer
                .inbound
                .iter()
                .find(|candidate| candidate.capability == capability)
                .map_or("disabled", |candidate| {
                    if candidate.state.is_enabled() {
                        "enabled"
                    } else {
                        "disabled"
                    }
                });
            let peer_outbound = peer
                .peer_outbound
                .iter()
                .find(|candidate| candidate.capability == capability)
                .map_or("disabled", |candidate| {
                    if candidate.state.is_enabled() {
                        "enabled"
                    } else {
                        "disabled"
                    }
                });
            let peer_inbound = peer
                .peer_inbound
                .iter()
                .find(|candidate| candidate.capability == capability)
                .map_or("disabled", |candidate| {
                    if candidate.state.is_enabled() {
                        "enabled"
                    } else {
                        "disabled"
                    }
                });
            (
                peer.endpoint_id.clone(),
                capability.id().to_owned(),
                state_label(preference.state.is_enabled()),
                inbound.to_owned(),
                peer_outbound.to_owned(),
                peer_inbound.to_owned(),
            )
        })
        .collect()
}

fn media_row(player: mist_app_contract::MediaPlayer) -> MediaRow {
    (
        player.id,
        player.endpoint_id,
        player.name,
        player.device.display_name,
        format!("{:?}", player.origin).to_lowercase(),
        format!("{:?}", player.status).to_lowercase(),
        player.metadata.title,
        player.metadata.artist,
        player.metadata.album,
    )
}

fn device_row(device: &ManagedDevice) -> DeviceRow {
    (
        device.endpoint_id.clone(),
        device.device.display_name.clone(),
        format!("{:?}", device.device.device_class).to_lowercase(),
        format!("{:?}", device.device.platform).to_lowercase(),
        match device.status {
            DeviceStatus::Disconnected => "disconnected",
            DeviceStatus::Connecting => "connecting",
            DeviceStatus::Connected => "connected",
        }
        .to_owned(),
        match device.transport {
            ConnectionTransport::Direct => "direct",
            ConnectionTransport::Relay => "relay",
            ConnectionTransport::Custom => "custom",
            ConnectionTransport::Unknown => "unknown",
        }
        .to_owned(),
        device.selected,
    )
}

fn state_directory() -> Result<PathBuf, Box<dyn Error + Send + Sync>> {
    if let Some(path) = env::var_os("XDG_STATE_HOME") {
        return Ok(PathBuf::from(path).join("mist"));
    }
    let home = env::var_os("HOME").ok_or("HOME is not set and XDG_STATE_HOME is unavailable")?;
    Ok(PathBuf::from(home).join(".local/state/mist"))
}

fn unix_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
        })
}

fn fdo_error(error: impl std::fmt::Display) -> zbus::fdo::Error {
    zbus::fdo::Error::Failed(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn origin(notification_id: &str) -> (String, String, Vec<String>) {
        ("peer".to_owned(), notification_id.to_owned(), Vec::new())
    }

    #[test]
    fn finds_desktop_id_for_a_source_notification() {
        let origins = HashMap::from([(7, origin("phone:1"))]);

        assert_eq!(desktop_id_for_source(&origins, "peer", "phone:1"), Some(7));
        assert_eq!(desktop_id_for_source(&origins, "other", "phone:1"), None);
        assert_eq!(desktop_id_for_source(&origins, "peer", "phone:2"), None);
    }

    #[test]
    fn replacement_resolves_the_original_source_notification() {
        let origins = HashMap::from([(7, origin("phone:1"))]);

        assert_eq!(
            source_id_for_replacement(&origins, 7).as_deref(),
            Some("phone:1")
        );
        assert_eq!(source_id_for_replacement(&origins, 0), None);
        assert_eq!(source_id_for_replacement(&origins, 8), None);
    }

    #[test]
    fn tracking_a_replacement_keeps_only_the_new_desktop_id() {
        let mut origins = HashMap::from([(7, origin("phone:1"))]);

        track_desktop_origin(&mut origins, 9, origin("phone:1"));

        assert_eq!(origins.len(), 1);
        assert_eq!(desktop_id_for_source(&origins, "peer", "phone:1"), Some(9));
    }

    #[test]
    fn sender_declared_silent_notifications_are_quiet() {
        let hints = HashMap::from([("suppress-sound".to_owned(), OwnedValue::from(true))]);

        assert_eq!(quiet_hint(&hints), Some(QuietHint::SuppressSound));
    }

    #[test]
    fn low_urgency_notifications_are_quiet() {
        let hints = HashMap::from([("urgency".to_owned(), OwnedValue::from(0_u8))]);
        let wide = HashMap::from([("urgency".to_owned(), OwnedValue::from(0_u32))]);

        assert_eq!(quiet_hint(&hints), Some(QuietHint::LowUrgency));
        assert_eq!(quiet_hint(&wide), Some(QuietHint::LowUrgency));
    }

    #[test]
    fn transient_notifications_are_quiet() {
        let hints = HashMap::from([("transient".to_owned(), OwnedValue::from(true))]);

        assert_eq!(quiet_hint(&hints), Some(QuietHint::Transient));
    }

    #[test]
    fn ordinary_notifications_are_relayed() {
        let hints = HashMap::from([
            ("urgency".to_owned(), OwnedValue::from(1_u8)),
            ("suppress-sound".to_owned(), OwnedValue::from(false)),
        ]);

        assert_eq!(quiet_hint(&hints), None);
        assert_eq!(quiet_hint(&HashMap::new()), None);
    }

    #[test]
    fn tracking_keeps_distinct_source_notifications() {
        let mut origins = HashMap::from([(7, origin("phone:1"))]);

        track_desktop_origin(&mut origins, 9, origin("phone:2"));

        assert_eq!(origins.len(), 2);
        assert_eq!(desktop_id_for_source(&origins, "peer", "phone:1"), Some(7));
        assert_eq!(desktop_id_for_source(&origins, "peer", "phone:2"), Some(9));
    }
}
