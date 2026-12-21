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
  service state. Extensions depend only on `mist-sdk`.
- `mist-connect/ffi` is the UniFFI facade; `mist-connect/linux` is the `mistd`
  daemon and `mist` D-Bus client; `mist-connect/mobile` is the KMP UI and
  Android host.
- `Host` is the only runtime seam an extension sees: authenticated channel
  send/request, namespaced KV storage, secrets, device manager, and task
  spawning. Core never decodes extension payloads. Channels negotiate
  `mist/ch/2/<name>` ALPNs; raw protocols register their own ALPNs and are
  gated on a trusted, paired endpoint.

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
Linux Secret Service with SQLite fallback), or the SQLite fallback. Multiple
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
identity constants live in `mist_connect/linux` (`identity.rs`).

Android deliberately has two application processes:

```text
main process                         :mist process
MainActivity/Compose                MistRuntimeService (foreground)
       │                                  ├── Rust Mist runtime owner
       └── AndroidMistController ─Binder──├── notification receive loop
                                          └── NotificationListenerService
```

Native handles never cross Binder. The service builds an `AppConfig` from its
private files directory and translates contract values into `Bundle` snapshots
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
  timer-driven synchronization.
- No process-global runtime or secret identity; all configuration comes from
  the embedding application's `AppConfig`.
