# Mist mobile application

This self-contained Gradle project owns the shared KMP UI and platform mobile
hosts. Android is currently the only configured target.

The application consumes the reusable KMP SDK from `mist-connect/kmp` as an
included Gradle build. The SDK provides the core runtime (`MistKmpRuntime`,
devices, pairing) and separately depend-able extension modules
(`mist-kmp-ext-blobs`, `...-notifications`, `...-clipboard`, `...-files`,
`...-media`, `...-vaults`). Each runtime owns a private Tokio runtime; service
operations are `suspend` wrappers over it, getters/constructors/shutdown are
synchronous, and the generated bindings live in `io.github.vafu.mist.sdk`,
`io.github.vafu.mist.kmp`, and `io.github.vafu.mist.ext.*`. Rust owns the SQLite
database, stable Iroh identity, trusted devices, addresses, and live sessions.
This app retains only its shared Compose UI and Android-specific host services.

`MistRuntimeService` builds the Android `AppConfig` once from its private
files directory (`filesDir/mist`) with app id / secret namespace
`io.github.vafu.mist`, creates the minimal KMP runtime with
`AndroidKeystoreSecretStore`, then attaches the blobs, notifications, clipboard,
files, media, and vault extensions under the same state directory. The service
and its process-local components delegate platform mechanics to the KMP SDK's
Android bridges: `AndroidNotificationBridge` and a thin listener/action-receiver
pair, `AndroidClipboard` with the SDK FileProvider, `AndroidFiles` inbox
publishing, and `AndroidLocalMediaSessions`/`AndroidRemoteMediaSession` for
media discovery and remote controls. Notification channels/icons/names, app
permissions, share-sheet entry points, file policy, and the `:mist` service/AIDL
lifecycle remain in this app. `AndroidSecretStore` wraps each secret with a
non-exportable Android Keystore AES-GCM key and stores ciphertext+IV in
app-private SharedPreferences; the Rust runtime wraps it with the SQLite
fallback store, so `Unavailable` Keystore entries use SQLite, while `Corrupt`
entries propagate and fail startup instead of rotating the identity.

The shared Compose UI consumes `MistController`, not a native runtime handle.
On Android, `AndroidMistController` binds to `MistRuntimeService` in the
dedicated `:mist` process. That foreground service owns the only Rust runtime
allocation and sends process-safe snapshots and asynchronous results over AIDL.
Activities can be destroyed and reattached without replacing the endpoint. A
future iOS host can provide an in-process controller with the same shared UI.

The Android notification listener runs in the service process and forwards
platform notifications through Binder to the Rust `NotificationChannel`.
Remote notifications are consumed and displayed by `MistRuntimeService`.
Notification posting permission and notification-listener access remain
separate user permissions.

Pairing uses Google Code Scanner in QR-only mode and passes the opaque
`mist:pair:1:...` payload to the service. The text field is retained as an
emulator/debug fallback. Device state is pushed reactively; the UI can select,
connect, disconnect, and forget trusted devices.

Build with:

```sh
ANDROID_HOME=/path/to/Android/Sdk ./gradlew check :android:assembleDebug --offline
```

The included `mist-connect/kmp` SDK builds `libmist_kmp.so` and generates the
Kotlin bindings; the app no longer generates its own UniFFI bindings or builds
a native library.
