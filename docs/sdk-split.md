# Mist SDK / channel split (working plan)

Target architecture:

```text
core/mist-core/        private runtime (endpoint, storage, pairing, devices, channels, protocols, executor)
core/mist-sdk/         public Rust/UniFFI contract types + traits (AppConfig, SecretStore, error types)
core/mist/             public runtime facade for embedders (MistFactory, MistRuntime, StartupError)
extensions/
  mist-ext-blobs/       blob store + iroh-blobs ALPN + BlobService seam
  mist-ext-notifications/
  mist-ext-clipboard/
  mist-ext-media/
  mist-ext-files/
  mist-ext-vault/
  mist-bundle/          shared composition bundle + service handles (ffi/linux)
mist-connect/
  linux/               former apps/cli (mist + mistd)
  mobile/              former apps/mobile (KMP Android)
  ffi/                 thin UniFFI facade (mist-connect-ffi) linking core + sdk + selected extensions
```

Key decisions:

- Capabilities are removed completely (no Capability types, storage, wire messages, D-Bus/CLI/UI).
- Every feature is a separate extension crate with its own payload/protocol; crates that carry UniFFI data types expose an optional `ffi` feature. `mist-ext-blobs` has no proto/build.rs (its transport is `iroh-blobs`), and its replica seam is behind the `replica` feature.
- Channels: ALPN `mist/ch/2/<name>`, length-delimited protobuf payloads, core never decodes payloads.
  - one-way frame on a uni stream (`send`)
  - request/response frame on a bi stream (`request` / `ChannelHandler::handle_request`)
  - inbound channel connections require a paired endpoint
- Core keeps: identity/pairing/device session (`mist/1`) for trusted devices, addresses, connected state,
  generic protocol (ALPN) registry, generic channel registry, outbox, SQLite storage, secrets, executor.
  Core knows nothing about blobs or vaults.
- Extensions receive an `Arc<dyn Host>` (endpoint, device info, attach channel/protocol handlers, targeted
  channel send/request, namespaced KV storage, secrets, executor) and register channel and protocol handlers
  via `Extension::attach`. Extensions are composed explicitly by the embedding application through
  `MistFactory::extension(...)` before `create()`; `MistRuntime::shutdown()` shuts them down in reverse order.
- Blobs live in `mist-ext-blobs`, exposed to other extensions through `BlobService` (import/download/export/
  authorize/release/ticket). Other extensions take `Arc<dyn BlobService>` in their constructors.
- Vaults live in `mist-ext-vault`, which owns the `iroh-replica` node, vault keys (via host secrets), and
  serves the `iroh-docs`/`iroh-gossip` ALPNs through the core protocol registry.
- Outbox is generic: bounded per-endpoint FIFO of `(channel, payload, optional tag)`; no feature knowledge.
  Echo suppression and notification tracking move into their extensions.
- `ffi` feature is optional in `mist-sdk` and extension crates; `mist-bundle` and `mist-connect-ffi` feature-gate optional plugins (`blobs`, `notifications`, `clipboard`, `files`, `media`, `vault`/`vaults`, `full` default). Requesting a plugin not compiled in returns `StartupError::Extension { name, reason: "plugin is not compiled into this build" }`.
- Mobile build package becomes `mist-connect-ffi` with lib name `mist_connect`.

Migration checklist:

1. [x] Move `core` -> `core/mist-core`, `core/app-contract` -> `core/mist-sdk`; move `apps/cli` and `apps/mobile` under `mist-connect/`.
2. [x] Rewrite `mist-sdk`: core types/traits only (devices, pairing, channels, host/extension seams), no capability.
3. [x] Strip capabilities and feature-specific logic from `mist-core`; add channel registry/connections/outbox + Host impl + KV storage.
4. [x] Add extension crates; port notifications first, then clipboard, media, files, vault.
5. [x] Rewire `mist-connect/linux` (remove capabilities, use extensions via SDK).
6. [x] Add `mist-connect/ffi` facade and update `mist-connect/mobile` build + Kotlin capability removal/renames.
7. [x] Build and test workspace (default + ffi feature builds), run tests.
8. [x] Move blob store into `mist-ext-blobs` and the replica node into `mist-ext-vault`; core exposes only
   generic protocol ALPN registration and `MistFactory::extension(...)` composition.

## AppConfig, secrets, and runtime ownership (2026-12-21)

- Every embedding application supplies `mist_sdk::AppConfig { app_id,
  secret_namespace, state_directory }` to `MistFactory::new`; library code has
  no hardcoded application/state/keyring defaults.
- `SecretStore` is part of the SDK contract (`mist_sdk::SecretStore`). Embedders
  can inject one via `MistFactory::secrets(Arc<dyn SecretStore>)`; Linux uses the
  platform OS store (`MistFactory::platform_secrets()`) under
  `AppConfig.secret_namespace` with SQLite fallback; the identity is loaded,
  migrated, or generated through the selected store.
- `mist-sdk::executor` was removed. The SDK owns no process-global Tokio
  runtime; Rust binding captures/injects an executor handle
  (`MistFactory::executor` or ambient Tokio, returning `StartupError::Executor`
  without a context). FFI `MistConnect` objects own independent multi-thread
  Tokio runtimes: constructors/getters/shutdown block synchronously over the
  owned runtime, and async service wrappers spawn onto its handle and await the
  join handle. No UniFFI `async_runtime`/`async-compat` fallback is used.
- Extension composition and descriptors continue to live outside core.

## Selective composition and custom extensions

- `mist-bundle` provides `MistBundle::create(config, device_info, BundleOptions)`
  with `PluginSelection`, optional files inbox, media provider/command
  handler, platform-secrets flag, injectable `SecretStore`, and
  `custom_extensions: Vec<Arc<dyn Extension>>`.
- FFI exposes `Plugin`, `MistConnectOptions`, `create_mist_connect_minimal`,
  and `create_mist_connect_with_options`; service accessors return optional
  handles matching the selected subset. Custom Rust extensions are not exposed
  as UniFFI callbacks.
- Extension descriptors are local composition metadata only (id, version,
  channels, raw protocol ALPN bytes). Validation rejects empty/duplicate ids,
  invalid/duplicate channels, duplicate protocols, channel/protocol collisions,
  and reserved `mist/1`/`mist/ch/2/` ALPNs in both bundle and runtime attach.
  Peers rely on paired trust + per-channel behavior; no capability negotiation is
  re-introduced (`mist/ch/2/<name>` remains the compatibility boundary).
- Secret errors are `Unavailable`/`Corrupt`/`Failed`; fallback only applies to
  `Unavailable`, corrupt entries propagate, and existing trusted state without
  an identity fails startup instead of rotating the endpoint identity.
- Extension limits: 64 active leases per extension with oldest eviction and
  release on shutdown; blob authorizations capped at 1024 and revoked with lease
  release; files 512 MiB with declared/actual size verification and
  non-overwriting inbox names; notifications/media validate actual image/
  artwork sizes and omit failed attachments; notification activations require
  the sender to be a recipient; files accept rejects forgotten sources.

## Transport abstraction

- `mist-sdk` default features include `iroh`, which enables the transport-bound
  `ProtocolHandler` and `IrohTransportHost` capability (`Host::iroh_transport`).
  `Host` itself and channel/device/KV/secret traits contain no Iroh types;
  `cargo check -p mist-sdk --no-default-features` compiles a transport-agnostic
  contract with Iroh optional.
- Iroh-native extensions (blobs, vault) call `host.iroh_transport()` for the
  endpoint and raw ALPN registration; all other extensions stay transport-free.
- `core/mist-sdk-contract-tests` implements a fake `Host`/`DeviceManager` and
  fake extension/channel handler against `mist-sdk` with `default-features =
  false`; its dependency graph contains no `iroh`.

## Blob/replica seam

- `BlobService` exposes `open_replica_node(endpoint, docs_directory)` returning
  a `dyn ReplicaNode` handle (`alpns`, `accept`, `create_vault`, `open_vault`,
  `join_vault`, `shutdown`). The concrete `iroh_blobs::api::Store` stays private
  to `mist-ext-blobs`; `mist-ext-vault` no longer depends on `iroh-blobs`.

## Host domains and runtime cleanup

- `Host` is composed of focused domain traits (`ChannelHost`, `KvHost`,
  `SecretHost`, `ExecutorHost`) plus identity/device/transport accessors.
  `send_immediate` was removed; `secret_delete` is retained for vault rollback.
  Lifecycle transitions Running→ShuttingDown→Closed check Host operations
  (`HostError::Closed`), close device/pairing streams (`DeviceError::Closed`,
  `DeviceEventError::Closed`, `PairingError::RuntimeClosed`), roll back partial
  extension attach registrations, and serialize attach/shutdown.
- The runtime caches one `RuntimeDeviceManager` and returns clones from
  `Host::device_manager`.
- Executor ownership is per runtime: binding uses an injected or ambient Tokio
  handle and `ExecutorHost::spawn`/`spawn_blocking` delegate to it. The SDK owns
  no process-global runtime (feature-gated `iroh` remains out of the core
  contract unless enabled). FFI owns one runtime per `MistConnect`.

## Channel response envelope (v2)

- Channel ALPN prefix is `mist/ch/2/<name>`. Bidirectional request streams use
  an explicit `[version=1, status, ...]` envelope: `Ok` carries payload bytes,
  `Err` carries a `ChannelErrorCode` + UTF-8 message. One-way frames remain
  opaque length-delimited payloads; handler errors are logged by the runtime.
- `ChannelHandler::handle_frame`/`handle_request` return typed `ChannelError`;
  `Host::request` validates envelope size/UTF-8/status, maps remote error
  envelopes to `HostError::RemoteError` (distinct from transport failures),
  rejects malformed envelopes as transport errors, and applies a 30s timeout
  (`HostError::Timeout`). Frame limits reserve envelope overhead and substitute
  `ChannelErrorCode::TooLarge` when a response cannot fit. `Host::send` validates
  locally registered channels.

## Outbox bounds and flush ordering

- Outbox queues are bounded per endpoint (default 256 messages and 8 MiB; bytes
  include channel/tag metadata and in-flight messages). Overflow rejects
  `Host::send` with `HostError::OutboxFull` rather than dropping frames.
- Queue and flush state share one mutex, eliminating the lost-wakeup race
  between the final pop and releasing the flush slot. Sends await stream
  acknowledgement with a 5s timeout; no-common-ALPN/protocol errors are
  permanent (dropped/logged), retryable failures requeue at the front and retry
  reactively on connection install or the next queued frame; queues remain
  process-local (not persisted).
