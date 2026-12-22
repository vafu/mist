# Mist KMP SDK

Reusable Kotlin Multiplatform bindings and Android platform bridges for the
Mist runtime and its optional extensions. Android is the configured target
today; generated bindings use the same UniFFI/Gobley pipeline as the Mist
mobile application.

## Modules

| Module | Kotlin packages | Purpose |
| --- | --- | --- |
| `:mist-kmp-core` | `io.github.vafu.mist.sdk`, `io.github.vafu.mist.kmp`, `io.github.vafu.mist.kmp.android` | `AppConfig`/device/pairing types, `MistKmpRuntime`, `MistDevices`, `MistPairing`, `AndroidKeystoreSecretStore`, `AndroidContent`, stream Flow adapters |
| `:extensions:mist-kmp-ext-blobs` | `io.github.vafu.mist.kmp.ext.blobs` | Shared blob service handle (`attachBlobs`) |
| `:extensions:mist-kmp-ext-notifications` | `io.github.vafu.mist.ext.notifications`, `io.github.vafu.mist.kmp.ext.notifications`, `.android` | Notification channel, `AndroidNotificationBridge`, listener-service base, permission helpers |
| `:extensions:mist-kmp-ext-clipboard` | `io.github.vafu.mist.ext.clipboard`, `io.github.vafu.mist.kmp.ext.clipboard`, `.android` | Clipboard channel, `AndroidClipboard` read/apply adapter, SDK FileProvider |
| `:extensions:mist-kmp-ext-files` | `io.github.vafu.mist.ext.files`, `io.github.vafu.mist.kmp.ext.files`, `.android` | File transfer channel, inbox Downloads publisher (`AndroidFiles`) |
| `:extensions:mist-kmp-ext-media` | `io.github.vafu.mist.ext.media`, `io.github.vafu.mist.kmp.ext.media`, `.android` | Media channel, local MediaSession discovery (`AndroidLocalMediaSessions`), remote MediaSession/notification (`AndroidRemoteMediaSession`) |
| `:extensions:mist-kmp-ext-vaults` | `io.github.vafu.mist.ext.vault`, `io.github.vafu.mist.kmp.ext.vaults` | Vault services (`attachVaults`) |
| `:native` | — | Packages `libmist_kmp.so` built from the Rust `mist-kmp-native` cdylib |

Every extension is a separate Gradle dependency. Feature extensions take the
`MistBlobs` handle returned by `attachBlobs`; `:native` is pulled transitively by
`:mist-kmp-core`. The Rust `mist-kmp-native` cdylib currently links all extension
components; a consumer that omits an extension Gradle module simply cannot call
that extension's Kotlin API.

## Runtime and platform bridge boundary

- `commonMain` holds protocol/domain services, generated UniFFI types, and
  `Flow` adapters over extension event streams.
- `androidMain` holds reusable Android mechanics that depend only on platform
  APIs, the attached extension handles, and a small config/callback object.
  Platform bridges are process-agnostic and never depend on an app's service,
  AIDL interface, activities, or process topology.
- The app owns policy: channel names/icons/branding, permission prompts, UI,
  share-sheet entry points, file acceptance and destination policy, runtime
  process/service lifecycle, and IPC across processes.
- Note that Android platform bridges are in-process: an extension handle
  (`MistNotifications`, `MistClipboard`, ...) is only valid in the process that
  owns the Rust runtime. Apps that put platform components in another process
  must provide their own bridge; apps that co-locate them can call the SDK
  bridges directly.

### Android manifest expectations

- **Clipboard**: the module ships a `FileProvider` with authority
  `${applicationId}.mist.clipboard` and path `files/mist/clipboard/` (matching
  `AndroidClipboardConfig.forContext`). Apps using the default should remove
  their own clipboard provider. Apps with custom storage/authority declare their
  own provider and pass a matching `AndroidClipboardConfig`.
- **Notifications**: apps declare a `NotificationListenerService` subclass of
  `AndroidNotificationListenerService` with `BIND_NOTIFICATION_LISTENER_SERVICE`
  permission and a `BroadcastReceiver` subclass for action/discard intents. The
  app supplies the bridge to those components (for example through a
  process-local holder) and calls `AndroidNotificationBridge.start(scope)`.
- **Media**: apps declare a `BroadcastReceiver` for media buttons/action intents
  and pass its class in `AndroidMediaSessionConfig.mediaReceiver`; the matching
  `AndroidLocalMediaSessions` needs the notification-listener component name
  used for `MediaSessionManager` access.

## Usage

Create the minimal core runtime first, then attach the extension modules the
application needs:

```kotlin
val runtime = createMistKmpRuntime(
    AppConfig(appId = "io.example.app", secretNamespace = "io.example.app", stateDirectory = stateDir),
    DeviceInfo(displayName = "phone", deviceClass = DeviceClass.PHONE, platform = Platform.ANDROID),
    MistKmpOptions(platformSecrets = false, localOnly = false),
    AndroidKeystoreSecretStore(context, "io.example.app"),
)
val blobs = attachBlobs(runtime, "$stateDir/blobs")
val notifications = attachNotifications(runtime, blobs, "$stateDir/notifications")
val clipboard = attachClipboard(runtime, blobs, "$stateDir/clipboard")
val devices = runtime.deviceManager()
val pairing = runtime.pairing()

val androidClipboard = AndroidClipboard(context)
androidClipboard.applyIncoming(clipboard, scope)
val notificationBridge = AndroidNotificationBridge(
    context,
    notifications,
    AndroidNotificationConfig(
        smallIcon = R.drawable.ic_stat_notification,
        channels = AndroidNotificationChannels(
            defaultId = "mist_messages",
            defaultName = "Messages from paired devices",
            silentId = "mist_silent",
            silentName = "Silent updates",
        ),
        actionReceiver = MyNotificationActionReceiver::class.java,
        contentIntent = { received -> openAppIntent(received) },
    ),
)
notificationBridge.start(scope)

// In a NotificationListenerService subclass:
// override fun notificationBridge() = processHolder.notificationBridge
// and call notificationBridge.onNotificationPosted(onPosted) / onNotificationRemoved(...).
runtime.shutdown()
```

`AndroidClipboard.readPrimaryClip()` / `apply(...)` work without a runtime
handle so a UI process can read local clipboard content and pass it over the
app's existing service boundary. `AndroidFiles` publishes received inbox files
into `Download/<downloadFolder>` on Android 10+; offer acceptance and destination
policy remain app-owned. `AndroidLocalMediaSessions` publishes active Android
players and provides a `MediaCommandHandler` for `attachMedia`;
`AndroidRemoteMediaSession` exposes remote Mist players as a local MediaSession
and optional notification.

Each `MistKmpRuntime` owns a private two-worker Tokio runtime; constructors,
getters, and `shutdown()` block on it, while service operations are `suspend`
wrappers that execute on the owned runtime. Dropping a pending Kotlin operation
aborts the spawned Rust task. Notification posting, clipboard access, media
integration and other platform UI remain the consuming application's
responsibility.

## Build

Bindings are generated from `mist-kmp-native` with the pinned Gobley generator
(`uniffi/*.toml` holds one config per Rust/UniFFI component). Native libraries
are built with `cargo ndk` for `arm64-v8a` and `x86_64`, API 26, using NDK
`30.0.16248370`.

```sh
ANDROID_HOME=/path/to/Android/Sdk ./gradlew \
  :mist-kmp-core:compileAndroidMain \
  :extensions:mist-kmp-ext-notifications:compileAndroidMain \
  :extensions:mist-kmp-ext-clipboard:compileAndroidMain \
  :extensions:mist-kmp-ext-files:compileAndroidMain \
  :extensions:mist-kmp-ext-media:compileAndroidMain \
  :native:assembleRelease --offline
```

The Rust unit tests cover minimal runtime wrappers and attaching every
extension:

```sh
cargo test -p mist-kmp-core -p mist-kmp-native --all-features
```
