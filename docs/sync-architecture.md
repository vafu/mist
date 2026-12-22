# Vault Sync RFC — Codebase Assessment and Phase 1 Plan

Status: Phase 1 integration landed (iroh-replica over the shared endpoint,
vault registry/membership, vault-key distribution, and `SecretStore` for
device/vault secrets). The earlier journal/apply/watcher plan below is kept
for context; the replicated layer now lives in `iroh-replica`.

> **Historical document (updated 2026-12-21):** Sections below describe the
> pre-split layout and earlier vault-sync plan; use `docs/architecture.md` and
> `docs/sdk-split.md` for the current SDK/runtime design. The current layout and
> verification summary are at the top, and the rest is retained for context.
>
> **Superseded (2026-12-20):** the blob store and replica node moved out of
> `mist-core` into `extensions/mist-ext-blobs` and `extensions/mist-ext-vault`.
> `mist-core` now only provides the generic protocol ALPN registry, channel
> registry, outbox, storage, secrets, and executor; apps compose extensions via
> `MistFactory::extension(...)`. See `docs/sdk-split.md` for the current layout.
> Section 1 below describes the pre-split layout.

## 1. Current Mist architecture

```text
apps/cli ── D-Bus ── mistd ── Arc<dyn MistApp>
apps/mobile/android service (own process, foreground) ── Binder ── shared KMP UI
                              │
                              ▼
                    mist-app-contract (platform-neutral traits/records)
                              ▲
                    mist-core (private implementation)
                     ├── runtime/builder.rs   MistBuilder, endpoint + ALPNs
                     ├── runtime/mod.rs       Session: connections, framing, routing
                     ├── transfer/            BlobStore trait + IrohBlobStore
                     ├── storage/             StateStore trait + SqliteStateStore
                     ├── pairing, devices, media, notifications
                     └── proto/               mist/1 protobuf frames
```

- One shared Rust core; all app-visible API lives in `core/app-contract` and is
  generated to Kotlin via UniFFI/Gobley. Protocol and state belong in Rust.
- `core/src/runtime/builder.rs`: `MistBuilder::bind()` configures the Iroh
  endpoint ALPNs to `[MIST_ALPN, iroh_blobs::ALPN, iroh_docs::ALPN,
  iroh_gossip::ALPN, VAULT_ALPN]`, loads `IrohBlobStore` against
  `file_store_directory`, starts an `iroh_replica::iroh_backend::IrohNode` over
  the same endpoint and blob store (persistent docs in `docs_directory`), and
  builds `Session`.
- `core/src/runtime/mod.rs`: `accept_connections()` dispatches by ALPN;
  `iroh_blobs::ALPN` goes to `files.serve(connection)`, `iroh_docs::ALPN` /
  `iroh_gossip::ALPN` go to `IrohNode::protocols().accept()`, `VAULT_ALPN`
  (`mist/vault/1`) handles a vault key/membership grant, everything else goes
  through `route_connection()` which requires a trusted, paired endpoint.
  `Session` owns `endpoint`, `devices`, `store`, `files: Arc<dyn BlobStore>`,
  `node: Arc<IrohNode>`, `secrets: Arc<dyn SecretStore>`, and a vault registry.
- `core/src/vault.rs`: `IrohVaults` implements the `Vaults` contract
  (`create(name, path)`, `list`, `members`, `grant`). Creating a vault requires
  an existing local directory, generates a `VaultKey`, persists it in the
  `SecretStore` under `vault-key:<vault_id>`, and binds the vault to that
  directory through `VaultResolver`. `core/src/vault_resolver.rs` implements
  `VaultResolver` (`resolve`, `bind`, `unbind`) over a local-only
  `vault_locations(vault_id, path)` table; locations are never replicated, and
  grants leave a received vault unplaced until the user binds a directory.
  Granting sends `VaultGrant{vault_id, name, ticket, key, access}` over
  `mist/vault/1` to a paired device; the receiver joins the docs namespace from
  the ticket, stores the key, and acknowledges with `VaultGrantAck`.
- `core/src/secrets/`: `SecretStore` trait (`get`, `set`, `delete` by name),
  `SqliteSecretStore` fallback, `SecretServiceStore` (Linux Secret Service via
  `zbus-secret-service-keyring-store` on a dedicated worker thread), and
  `FallbackSecretStore`. `MistFactory::platform_secrets()` opts into the OS
  keystore under `AppConfig.secret_namespace` (`mistd` builds it from
  `MIST_SECRET_SERVICE`, defaulting to `io.github.vafu.mist`); tests and
  `local_only()` without an injected store use the SQLite table.
  Legacy `local_identity` rows are migrated into the OS store on startup.
- `core/src/transfer/mod.rs`: `BlobStore` trait —
  `import_file`, `download(provider, hash)`, `export`, `serve`, `authorize`,
  `ticket`. `IrohBlobStore` (`transfer/service.rs`) wraps `FsStore` +
  `Downloader` + a per-peer `ShareAuthorization` allow-list; provider events are
  filtered so only explicitly authorized `(peer, hash)` raw blobs are served.
  Only `BlobFormat::Raw`, single-hash offers, no encryption wrapper, no CDC.
- `core/src/storage/mod.rs`: `StateStore` trait (identity, devices, addresses,
  selected state, `secrets`, `vaults`, `vault_members`, `vault_locations`)
  implemented by `SqliteStateStore` (`storage/sqlite.rs`), SQLite WAL with
  tables `local_identity`, `devices`, `addresses`, `secrets`, `vaults`,
  `vault_members`, `vault_locations`.
- Identity/authorization: 32-byte Iroh secret key persisted through
  `SecretStore` (OS keystore on Linux with SQLite fallback); device trust
  established by single-use pairing token; trusted endpoint IDs are the only
  peers allowed past `route_connection` and the vault-grant handler. Vault keys
  are a separate capability from pairing; read-only tickets cannot publish
  records. `Forget` removes trust + addresses via foreign keys.
- Android: `MistRuntimeService` in a dedicated `:mist` process owns the Rust
  app; app-private storage is a single `filesDir/mist` path. No SAF/vault
  directory access, no widget, no separate event storage. Vault locations are
  local `PathBuf` values passed through UniFFI as strings (`custom_type!`).
- Growth rules (`docs/architecture.md`): feature protocol/state in Rust;
  app-visible types start in `mist-app-contract`; platform dependencies enter
  via narrow traits; no polling/timers — coordination is reactive.

## 2. Reusable abstractions

- `BlobStore` / `IrohBlobStore`: reuse for content-addressed payload transfer,
  but docs needs a `BlobFormat` and authorization story; currently raw-only and
  per-hash authorized.
- `StateStore` / `SqliteStateStore`: extend with vault, file-version, journal
  index, checkpoint, and ingestion tables (local query/index/operational state
  only; iroh-docs remains the distributed source of truth).
- `MistBuilder`/`Session`: add docs/gossip ALPNs and protocol routing; keep
  `mist/1` session framing separate.
- Pairing/device trust: device identity (`EndpointId`) is the natural
  `DeviceId`; vault keys must be a separate capability (pairing must not imply
  vault access).

## 3. iroh-blobs assessment

Pinned `iroh-blobs = 0.104.1` (workspace). `IrohBlobStore` is a single shared
store serving authorized raw blobs; `import_file` copies into the store and
returns a `BlobTicket`; downloads are explicit provider+hash; transfers are
resumable at the iroh-blobs level. Gaps for the RFC: no encrypted content
addressing (encrypt before import), no docs integration, and no
multi-hash/batch authorization. Content-defined chunking is not needed for
Phase 1.

## 4. iroh-docs 0.101.0 findings and RFC incompatibilities

Latest `iroh-docs` is 0.101.0. Its model is a **mutable key-value set per
namespace**, not a revision log:

- A replica is a 32-byte namespace; entries are `(namespace, author, key) ->
  (content_hash, len, timestamp_micros)`. Content bytes live in the blobs store;
  docs stores only hash/len/time. Entries are signed by the namespace secret
  and author key.
- **Last-writer-wins per `(author, key)` by record timestamp/hash.** Writing
  the same key+author replaces the previous record; old revisions are not
  retained. Prefix `del` inserts an empty tombstone that removes older entries
  under the prefix. Therefore the RFC's mutable `FileEntry` with an embedded
  `VersionVector` is incompatible: history must be **immutable, uniquely keyed
  records** (one entry per version/event), never overwrites.
- Remote entry timestamps more than 10 minutes in the future are rejected.
  Timestamps are wall-clock, not causal.
- `LiveEvent` stream: `InsertLocal`, `InsertRemote{from, entry,
  content_status}`, `ContentReady`, `NeighborUp/Down`, `SyncFinished`. Remote
  entries can auto-download blobs via `DownloadPolicy`
  (`NothingExcept`/`EverythingExcept` prefix/exact filters).
- `Query`: all, by author, key exact/prefix, `single_latest_per_key`, sorted
  asc/desc, limit/offset, `include_empty`. `Doc::get_exact(author, key,
  include_empty)`, `get_many`, `subscribe`.
- Tickets: `DocTicket { capability: Write(NamespaceSecret) | Read(NamespaceId),
  nodes }`; `Doc::share(ShareMode::Read|Write, AddrInfoOptions)`.
- API surface: `Docs::persistent(path)`/`Docs::memory()` builder over an
  endpoint, `iroh_blobs::api::Store`, and `iroh_gossip::net::Gossip`; `DocsApi`
  for create/drop/import/open/list/authors; `Doc` for entries/share/sync/
  subscribe/download policy; `Engine::spawn` + protocol handler for
  `iroh_docs::ALPN` and `iroh_gossip::ALPN`.
- **Dependency conflict (resolved 2026-12-17):** `iroh-docs 0.101.0` requires
  `iroh-blobs 0.103.x` (resolves 0.103.1), while Mist pinned `=0.104.1`.
  Resolved by aligning Mist to the iroh-docs 0.101 dependency set:
  `iroh = 1.7.0`, `iroh-base = 1.7.0`, `iroh-blobs = 0.103.1` (same versions as
  `iroh-replica`). Only API change: `Downloader::builder(..).build()` ->
  `Downloader::new(..)` in `core/src/transfer/service.rs`. Full mist-core test
  suite passes on the aligned versions. Revisit when iroh-docs supports 0.104+.

Consequences for the RFC:

- Event journal: use a separate docs namespace, one unique key per event
  (e.g. `device_id || sequence` or event ID), immutable — append only, never
  `del`. Larger payloads in blobs; entry value is the payload hash/len.
- Manifest: separate namespace with immutable version records; `file_id` is
  independent of path so renames preserve identity; path changes are new
  records. Causal ordering needs explicit per-device counters/parents in the
  records (docs provides set convergence and last-writer semantics, not causal
  version vectors). Concurrent versions are distinct keys and all survive;
  reconciliation policy runs locally and emits new records.
- No docs guarantee of cross-device ordering or exactly-once delivery;
  ingestion must be idempotent by event ID.

## 5. Smallest useful integration plan (Phase 1)

Concrete modules (adapt names to existing style; do not restructure unrelated
code):

```text
core/src/sync/
  mod.rs            VaultSync trait + domain records
  manifest.rs       immutable version/change records, encoding
  reconciliation.rs causal compare, conflict detection
  conflict.rs       conflict record + recoverable paths
  apply.rs          atomic local filesystem apply
  watcher.rs        debounced filesystem observation (later in Phase 1)
core/src/journal/
  mod.rs            Journal trait/records; sequence counter
  event.rs          immutable event schema + stable IDs
core/src/docs/      docs engine wiring, ALPN routing, ticket share
```

Interfaces: define trait-first contracts (`VaultSync`, `Journal`, `VaultKeyStore`)
in core, with iroh-docs and SQLite implementations wired at the builder
boundary. App-visible operations start in `core/app-contract` (create/join
vault, list status, resolve conflict) and are generated for Kotlin.

Schemas: SQLite tables `vaults`, `vault_devices`, `file_entries`,
`file_versions`, `journal_events`, `sync_checkpoints`, `conflicts` (indexes
only; docs namespaces `vault-files` and `vault-events` hold replicated state).
File identity: `FileId` independent of path; version record has `file_id`,
encrypted path, blob hash, size, per-device sequence + causal parents,
timestamp, deleted flag. Events are one immutable key per event with
`event_id`, `device_id`, `sequence`, timestamps, type, file/revision refs,
payload blob hash, parent events.

Phase 1 scope/tests: create vault (namespace + secret), enroll two devices,
publish immutable version records, transfer blobs, reconcile offline edits,
preserve both concurrent versions with conflict record, deletion/tombstone
behavior, duplicate/out-of-order delivery, interrupted transfer resume.
Success: two devices edit a directory offline, reconnect, converge without
losing either version.

Open decisions to resolve first: encryption envelope before blob import;
vault key distribution/trust boundary;
Android vault directory access via SAF and widget storage; whether server holds
vault keys for ingestion (explicit authorized plaintext endpoint).
