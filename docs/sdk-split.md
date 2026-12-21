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
- Every feature is a separate extension crate: own `proto/`, `build.rs`, `ffi` cargo feature.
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
- Outbox is generic: per-endpoint FIFO of `(channel, payload, optional tag)`; no feature knowledge.
  Echo suppression and notification tracking move into their extensions.
- `ffi` feature is optional in `mist-sdk` and every `mist-ext-*`; the facade crate enables them and exports
  `MistConnect` + `create_mist_connect[_with_media]` for mobile bindings.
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
  runtime; the runtime captures the executor handle of the async context that
  binds it. FFI async exports await directly and use UniFFI's Tokio compat
  runtime.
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
  channels, protocols). Peers rely on paired trust + per-channel behavior; no
  capability negotiation is re-introduced in this pass (`mist/ch/2/<name>` ALPN
  versioning remains the compatibility boundary).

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
  Unused `send_immediate` and `secret_delete` were removed; `HostError::Executor`
  is gone.
- The runtime caches one `RuntimeDeviceManager` and returns clones from
  `Host::device_manager`.
- Executor ownership is per runtime: binding captures the caller's Tokio
  handle and `ExecutorHost::spawn`/`spawn_blocking` delegate to it. The SDK
  owns no process-global runtime (feature-gated `iroh` remains out of the core
  contract unless enabled).

## Channel response envelope (v2)

- Channel ALPN prefix is `mist/ch/2/<name>`. Bidirectional request streams use
  an explicit `[version=1, status, ...]` envelope: `Ok` carries payload bytes,
  `Err` carries a `ChannelErrorCode` + UTF-8 message. One-way frames remain
  opaque length-delimited payloads; handler errors are logged by the runtime.
- `ChannelHandler::handle_frame`/`handle_request` return typed `ChannelError`;
  `Host::request` maps remote error envelopes to `HostError::RemoteError`
  (distinct from transport failures) and rejects malformed envelopes as
  transport errors.

## Outbox bounds and flush ordering

- Outbox queues are bounded per endpoint (default 256 messages and 8 MiB; bytes
  include channel/tag metadata and in-flight messages). Overflow rejects
  `Host::send` with `HostError::OutboxFull` rather than dropping frames.
- Queue and flush state share one mutex, eliminating the lost-wakeup race
  between the final pop and releasing the flush slot. Failed sends requeue at
  the front and retry reactively on connection install or the next queued
  frame; queues remain process-local (not persisted).
