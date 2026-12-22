# Mist mobile application

This self-contained Gradle project owns the shared KMP UI and platform mobile
hosts. Android is currently the only configured target.

Rust defines `mist-connect-ffi` (lib `mist_connect`), which composes the
`mist-core` runtime with the `mist-ext-*` extensions; UniFFI metadata and the
pinned Gobley generator produce KMP `expect` declarations and Android `actual`
implementations. The facade exports synchronous `createMistConnect(AppConfig, DeviceInfo)`,
`createMistConnectMinimal(...)`, and
`createMistConnectWithOptions(AppConfig, DeviceInfo, MistConnectOptions, handler?, secretStore?)`,
along with full-bundle compatibility wrappers. Each `MistConnect` owns its own
Tokio runtime; service accessors return concrete wrapper objects (`MistDevices`,
`MistPairing`, `MistNotifications`, `MistClipboard`, `MistFiles`, `MistMedia`,
`MistVaults`, ...). Network/service methods remain `suspend` and execute on the
owned runtime; getters, constructors, and shutdown are synchronous. Rust owns the
SQLite database, stable Iroh identity, trusted devices, addresses, and live
sessions. Platform types (`AppConfig`, `DeviceInfo`, devices, pairing) are
generated into the `io.github.vafu.mist.sdk` package; the composed facade lives
in `io.github.vafu.mist.connect`.

`MistRuntimeService` builds the Android `AppConfig` once from its private
files directory (`filesDir/mist`) with app id / secret namespace
`io.github.vafu.mist`, and passes it to the FFI constructor together with
`AndroidSecretStore`. `AndroidSecretStore` wraps each secret with a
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
ANDROID_HOME=/path/to/Android/Sdk ./gradlew check :android:assembleDebug
```
