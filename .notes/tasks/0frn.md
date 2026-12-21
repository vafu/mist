---
title: Mist SDK plugin architecture
tags:
- kind/task
- priority/medium
- status/done
---
Turn Mist into a reusable SDK: core owns endpoint/identity, pairing, trusted devices, capabilities, session transport, and a plugin host. Existing features (notifications, clipboard, media, file transfer, vaults) become optional plugins selected at composition time. Keep Sich only as one consumer example; Android/KMP should expose SDK-like creation/plugin composition. First slice: generic plugin host + protocol/outbox dispatch + builder plugin registration + extract built-in feature plugins; preserve Mist bridge app behavior via plugin bundle; tests for minimal core and selective plugins.

## Progress (2026-12-20, per docs/sdk-split.md)

- Steps 1–3: moved crates under core/mist-{core,sdk} and mist-connect/{linux,mobile}; rewrote mist-sdk (channels/extension/host seams); stripped mist-core (no capabilities/features), added ChannelRegistry + `mist/ch/1/<name>` ALPNs, generic outbox, Host impl, `extension_kv` storage, vault helpers, extension-attaching MistFactory.
- Step 4: added `extensions/mist-ext-{notifications,clipboard,files,media,vault}` each with own proto/build.rs/ffi feature and service traits (NotificationChannel, Clipboard, FileTransfer, Media + MediaProvider/MediaCommandHandler, Vaults + VaultResolver), implemented over `Arc<dyn Host>` channels ("notifications", "clipboard", "files", "media", "vault").
- Step 5: `mist-connect/linux` rewired to extensions (App wrapper over Arc<MistRuntime>), capabilities removed from D-Bus interface, CLI, output models.
- Step 6: `mist-connect/ffi` facade crate (`mist-connect-ffi`, lib `mist_connect`) exporting `MistConnect` + `create_mist_connect[_with_media]`; mobile gradle/uniffi configs updated to mist-connect-ffi + per-ext configs; Kotlin/Android sources renamed to `io.github.vafu.mist.{connect,ext.*}`, capabilities UI/controller/AIDL/snapshot fields removed, MistRuntimeService uses `createMistConnectWithMedia` and `MistConnect`. Mobile gradle build not run here (needs Android SDK/NDK and gobley bindgen; generated bindings under build/ are stale).
- Step 7: `cargo fmt --all`; `cargo clippy --workspace --all-targets --all-features` clean; `cargo test --workspace --all-features` pass (15 core + 2 output + 6 main + 8 mistd tests).

## Known follow-ups

- Vault extension grants send an empty `key` field (host API exposes tickets but not vault key material); need host/secret path for key delivery.
- Media extension does not yet download/attach artwork paths on inbound snapshots or clear remote players on disconnect.
- Mobile gradle/KMP build (gobley-uniffi-bindgen + cargo ndk) not executed in this environment.
## Progress (2026-12-21): blob store and replica node moved out of core

- Added `extensions/mist-ext-blobs` (`BlobService` seam + `BlobsExtension`): owns `FsStore`/`Downloader`/`ShareAuthorization`, registers `iroh_blobs::ALPN` through `Host::attach_protocol`, leases imported blobs. Clipboard, files, media, notifications, vault now take `Arc<dyn BlobService>` and directories in their constructors.
- `mist-core` no longer depends on iroh-blobs/docs/gossip/replica or has `transfer/`, `vault.rs`, `vault.proto`, vault storage tables, or blob/vault host methods. Core exposes a generic `ProtocolRegistry` + `Session::attach_protocol`; `MistFactory::extension(...)` composes extensions before `create()`, `MistRuntime::shutdown()` tears them down in reverse order.
- `mist-ext-vault` owns the `iroh-replica` `IrohNode` (opens it with `host.endpoint()` + `blobs.store()`), serves `iroh-docs`/`iroh-gossip` ALPNs, generates/stores vault keys via `host.secret_set("vault-key:<id>")`, and now sends the key bytes in `VaultGrant`.
- Rewired `mist-connect/ffi` and `mist-connect/linux` to compose `BlobsExtension` + the five feature extensions via `MistFactory::extension(...)`.
- Updated `docs/sdk-split.md` and marked `docs/sync-architecture.md` layout section superseded.
- Verification: `cargo check --workspace --all-targets --offline`, `cargo clippy --workspace --all-targets --all-features`, `cargo test --workspace --all-features` all pass.

## Progress (2026-12-21)

- Review follow-ups completed: Mist isolation (nfmv 1.1–1.7), SDK facade (vgsf 2.1–2.5), selective composition/FFI (1f2o 3.1–3.6), and Iroh/blob-store abstraction (e8g2 4.1–4.6) are all done and tested.
- Added `mist` facade, `mist-bundle`, feature-gated Iroh transport seam, domain-split Host, channel v2 envelope, bounded race-free outbox, extension descriptors, and Android Keystore secret store.
- Verified: cargo fmt --check, cargo clippy -D warnings (all targets/features), cargo test --workspace (default + all features), mist-sdk --no-default-features, Android `:android:compileDebugKotlin`.
