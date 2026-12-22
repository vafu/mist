# Architecture

Mist is a native Rust SDK with platform bindings around one shared runtime.
Every entrant supplies its own application configuration (application id,
secret-service namespace, and state directory) and composes only the extensions
it needs.

## Dependency boundaries

```text
embedding app / FFI / Linux daemon
                │
                ├── mist (facade: MistFactory, MistRuntime, StartupError)
                │       └── mist-core (private runtime implementation)
                │               ├── Iroh endpoint and sessions
                │               ├── SQLite state store
                │               └── generic channel/protocol registries + outbox
                │
                └── mist-sdk (contracts: Host, Extension, channels, devices,
                               pairing, AppConfig, SecretStore)
                        ▲
                        └── mist-ext-* extensions (blobs, notifications,
                            clipboard, media, files, vault)
```

- `core/mist-sdk` is the contract crate. It contains platform-neutral records,
  errors, and traits (`Host`, `Extension`, `ChannelHandler`, `ProtocolHandler`,
  `DeviceManager`, `Pairing`, `AppConfig`, `SecretStore`) plus optional UniFFI
  exports. It has no feature knowledge and does not own a global runtime.
- `core/mist-core` implements the runtime. Its concrete endpoint, device
  registry, connections, storage, and protobuf types are private. Embedding
  code does not depend on `mist-core` directly (see the `mist` facade task).
- `extensions/mist-ext-*` own feature protocols and payload formats. Each
  registers channel(s) or raw protocol ALPNs through `Host` and keeps its own
  service state. Extensions depend on `mist-sdk`; Iroh-bound extensions
  (`mist-ext-blobs` with its `replica` feature and `mist-ext-vault`) are explicit
  exceptions, while non-blob extensions avoid direct `iroh-blobs` types.
- `mist-bundle` composes optional extensions. Its Cargo features (`blobs`,
  `notifications`, `clipboard`, `files`, `media`, `vault`, `full` default) and
  matching FFI features let minimal builds omit extensions/`iroh-replica`; the
  default full build links every plugin.
- `mist-connect/ffi` is the monolithic UniFFI facade for non-KMP embedders.
  Each `MistConnect` owns a private multi-thread Tokio runtime (2 workers);
  constructors/getters/shutdown are synchronous blocking calls over it, while
  network/service methods are `suspend` wrappers that spawn onto the owned
  runtime and abort on drop. Service trait interfaces are not exported directly
  to UniFFI; concrete wrapper objects (`MistDevices`, `MistFiles`, ...) and event
  streams are.
- `mist-connect/kmp` is the reusable Kotlin Multiplatform SDK. Its Rust
  components are split by domain: `mist-kmp-core` owns the minimal runtime
  (`MistKmpRuntime`), and each extension has a KMP wrapper crate exposing an
  `attach_*` function plus a concrete service wrapper. The `mist-kmp-native`
  cdylib links all components and packages as `libmist_kmp.so`; Gradle modules
  expose `:mist-kmp-core` and each `:extensions:mist-kmp-ext-*` as separate
  dependencies. KMP wrapper futures use abort-on-drop task handles.
  Extension `androidMain` also contains reusable platform bridges that depend
  only on Android APIs, the attached extension handle, and app-supplied
  config/callbacks: `AndroidNotificationBridge`/listener base,
  `AndroidClipboard`, `AndroidFiles`, `AndroidLocalMediaSessions`,
  `AndroidRemoteMediaSession`, plus core `AndroidKeystoreSecretStore` and
  `AndroidContent` helpers. Platform bridges are in-process and do not know the
  app's process/AIDL layout. The consuming app owns permissions, branding,
  UI, share/file policy, and service/process lifecycle. `mist-connect/linux`
  is the `mistd` daemon and `mist` D-Bus client; `mist-connect/mobile` is the
  KMP UI and Android host consuming the KMP SDK.
- `Host` is the only runtime seam an extension sees, split into domain traits
  (`ChannelHost`, `KvHost`, `SecretHost`, `ExecutorHost`) plus identity/device
  and feature-gated Iroh transport accessors. Core never decodes extension
  payloads. Channels negotiate `mist/ch/2/<name>` ALPNs and bidirectional
  requests use a versioned `Ok`/`Err` response envelope; raw protocols register
  their own ALPNs and are gated on a trusted, paired endpoint. Extension
  descriptors (id/version/channels/raw protocol ALPN bytes) are validated for
  duplicates, cross-collisions, and reserved `mist/1`/channel ALPN namespaces.
- Secret errors distinguish `Unavailable` (fallback allowed), `Corrupt` (propagate;
  never rotate identity), and `Failed`. Missing identity with existing trusted
  devices fails startup instead of generating a new key.

## Identity and persistence

Every production host supplies an `AppConfig`:

```rust
AppConfig {
    app_id: "io.github.vafu.mist",          // embedding application identity
    secret_namespace: "io.github.vafu.mist", // OS keyring namespace
    state_directory: "...",                 // app-private state directory
}
```

Rust persists in SQLite below `state_directory`:

- trusted endpoint IDs and authenticated device metadata;
- each device's user-controlled selected state;
- transport addresses with their provenance;
- extension KV state (`extension_kv` namespace prefixes).

The 32-byte Iroh device secret key and extension secrets (for example vault
keys) live in the configured `SecretStore`: an embedding-supplied store
(`MistFactory::secrets`), the platform keystore (`MistFactory::platform_secrets`,
Linux Secret Service with SQLite fallback), or the SQLite fallback. Android
Keystore errors map decrypt/key-invalidated failures to `Corrupt` and provider
failures to `Unavailable`. Multiple
runtimes in one process keep separate identities, state directories, and
secret namespaces. Existing malformed identity or device data fails startup;
Mist never silently replaces a corrupt identity.

The stored address lookup implements Iroh's native `AddressLookup`. Address
records use add/remove operations and retain provenance (`pairing_offer` or
`authenticated_peer`). Pairing tickets bootstrap the first connection, while
authenticated session hellos and subsequent address snapshots update future
reachability. Iroh publishes local address changes into a watch channel; Mist
forwards those changes over the existing authenticated `mist/1` session. There
is no address ALPN, polling loop, or refresh timer.

## Pairing and sessions

An invitation contains an Iroh endpoint ticket and a random single-use token.
The accepting peer proves possession before either side accepts device metadata,
secrets, or addresses. Iroh authenticates and encrypts the transport; Mist's
token authorizes the previously unknown endpoint to enter the trusted device
store.

Each trusted device has independent metadata, selected state, connection state,
generation, and Iroh connection. Replacing a connection increments its
generation so an old close event cannot mark the replacement offline. Iroh can
migrate a connection among direct IP, relay, and custom transports; path events
update `ManagedDevice` reactively.

`DeviceManager` exposes only user decisions: list/get, subscribe, select,
connect, disconnect, and forget. Forget closes any live connection and removes
trust, metadata, and addresses through SQLite foreign-key cleanup.

## Application processes

Linux uses a native daemon and a thin D-Bus client:

```text
mist CLI ── io.github.vafu.Mist1 ── mistd ── MistRuntime + extensions ── Iroh peers
                                      │
                                      └── org.freedesktop.Notifications
```

`mistd` builds one `AppConfig` (`$XDG_STATE_HOME/mist` or
`$HOME/.local/state/mist`, keyring namespace from `MIST_SECRET_SERVICE`),
composes the full extension bundle, publishes device/connection properties and
signals, monitors freedesktop notifications, and displays remote notifications
through the standard notification service. Linux D-Bus/MPRIS/notification
identity constants live in `mist-connect/linux` (`identity.rs`).

Android deliberately has two application processes:

```text
main process                         :mist process
MainActivity/Compose                MistRuntimeService (foreground)
       │                                  ├── Rust Mist runtime owner
       └── AndroidMistController ─Binder──├── notification receive loop
                                          └── NotificationListenerService
```

Native handles never cross Binder. The service builds an `AppConfig` from its
private files directory, calls the synchronous FFI constructor with
`AndroidSecretStore`, and translates contract values into `Bundle` snapshots
and asynchronous result callbacks. The shared KMP UI depends only on
`MistController`; a future iOS host can implement that same controller
in-process while retaining the same runtime contract. Closing or recreating an
activity does not restart the endpoint.

## Growth rules

- Feature protocol and state live in Rust.
- App-visible types and operations start in `mist-sdk` and are generated for
  Kotlin when the `ffi` feature is enabled.
- Construction and Iroh host configuration stay in the runtime facade; core
  internals stay private.
- Every platform dependency entering the runtime uses a narrow trait.
- Addresses and protobuf types stay private to extensions.
- Production coordination is reactive: no sleeps, polling intervals, or
  timer-driven synchronization (outbox retries are triggered by connection
  install/new sends, request timeout is a bounded 30s operation guard).
- No process-global runtime or secret identity: Rust runtimes capture/inject
  their executor handle (`MistFactory::executor` or ambient Tokio), FFI
  `MistConnect` objects own independent runtimes, and all configuration comes
  from the embedding application's `AppConfig`.
- Binding without a Tokio context returns `StartupError::Executor` rather than
  panicking.
