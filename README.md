# Mist (Міст)

Mist is an Iroh-based bridge between devices and an alternative to KDE
Connect. The shared runtime and native applications are written in Rust.
Platform bindings reuse the same Rust-owned Iroh endpoint and connection.

The repository currently contains:

- `core/mist-sdk`, the contract crate (platform-neutral records, traits,
  `AppConfig`, `SecretStore`, optional UniFFI exports).
- `core/mist-core`, the private runtime implementation (Iroh endpoint,
  sessions, generic channels/protocols/outbox, SQLite state, secrets, pairing,
  devices).
- `extensions/mist-ext-*`, optional feature extensions (blobs, notifications,
  clipboard, media, files, vault) composed by the embedding application.
- `mist-connect/ffi`, the UniFFI facade for non-KMP embedders and existing tests.
- `mist-connect/kmp`, the reusable Kotlin Multiplatform Mist SDK (core runtime,
  generated extension handles, and reusable Android platform bridges).
- `mist-connect/linux`, the `mistd` Linux daemon and its thin D-Bus CLI `mist`.
- `mist-connect/mobile`, the shared KMP mobile application and Android host.

## Build and test

```sh
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all --check
```

Build the KMP SDK and the Android application with:

```sh
cd mist-connect/kmp
ANDROID_HOME=/path/to/Android/Sdk ./gradlew :mist-kmp-core:compileAndroidMain --offline

cd ../mobile
ANDROID_HOME=/path/to/Android/Sdk ./gradlew check :android:assembleDebug --offline
```

The mobile application consumes `mist-connect/kmp` as an included Gradle build
and uses its generated bindings and reusable Android bridges (notifications,
clipboard, files, media, Keystore) instead of duplicating platform glue. The
SDK generates Kotlin bindings from `mist-kmp-native` with Gobley and builds
`libmist_kmp.so` for Android. App branding, permissions, UI, file destinations,
and runtime process/service lifecycle remain in the app. The Android foreground service runs in a dedicated
`:mist` process; the activity is a Binder-backed controller and does not own
native state.

Run the Linux daemon, then start pairing from the D-Bus CLI. `mist pair`
returns immediately after printing both a terminal QR code and the opaque
invitation text; `mistd` continues accepting it in the background:

```sh
cargo run -p mist-cli --bin mistd
cargo run -p mist-cli --bin mist -- pair
```

To pair with Android, scan the QR code in the app or paste the invitation into
its debug field. Its authorization token is single-use and remains active until
it is consumed, replaced, cancelled, or the runtime shuts down.

The Linux D-Bus service is `io.github.vafu.Mist`, at
`/io/github/vafu/Mist`, with interface `io.github.vafu.Mist1`. Packaging files
for D-Bus and systemd user activation live under `mist-connect/linux/dbus-1`
and `mist-connect/linux/systemd/user`. Useful commands include:

```sh
mist status
mist devices
mist select <endpoint-id>
mist connect <endpoint-id>
mist disconnect <endpoint-id>
mist forget <endpoint-id>
mist notify "Title" "Body"
mist watch
```

Add `--json` to `status`, `devices`, `pair`, or `watch` for machine-readable
output. `watch --json` prints one JSON object per line.

On Linux, `mistd` monitors calls to the standard desktop notification service
and forwards them to selected devices. Notifications received from a peer are
published through that same desktop service. On Android, a
`NotificationListenerService` forwards local notifications into the Rust
channel, while remote notifications are posted through Android's native
notification manager. Mist filters its own Android notifications to prevent
echo loops.

Rust persists trusted devices, selection state, address records, and extension
KV state in SQLite below the configured `AppConfig.state_directory`; the Iroh
device identity and extension secrets live in the configured `SecretStore`
(SQLite fallback, Linux Secret Service, Android Keystore callback, or an
embedding-supplied store). Corrupt secret entries fail startup instead of
rotating the identity. `mist` runtime bindings accept an injected Tokio handle
or use the ambient runtime; the FFI facade owns one Tokio runtime per
`MistConnect`. Linux
uses `$XDG_STATE_HOME/mist` (falling back to `$HOME/.local/state/mist`) and
`MIST_SECRET_SERVICE` for the keyring namespace; Android uses its app-private
files directory.

See [the architecture notes](docs/architecture.md) for the native/KMP ownership
boundary.
