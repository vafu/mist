---
title: 1.4 Remove global executors from SDK and FFI
tags:
- kind/task
- priority/medium
- status/done
---
1.4 Scope: Remove global executors from SDK and FFI.
- Delete core/mist-sdk/src/executor.rs and `pub mod executor;` in lib.rs (zero callers). SDK exposes async traits only; no knowledge of runtime.
- FFI: remove shared_runtime()/futures_block_on(); exported async constructors await factory.create().await directly. Verify uniffi tokio feature for async support.
- User decision (m03548): yes, sdk should not know about runtime.
Deliverable: no OnceLock runtime in sdk/ffi; cargo check workspace.

## Progress (2026-12-21)

- Deleted `mist-sdk::executor`; removed the SDK's `tokio` dependency and global runtime.
- FFI no longer has `shared_runtime()`/`futures_block_on()`; async constructors await `factory.create().await` directly. Enabled UniFFI `tokio` feature and annotated async exports with `async_runtime = "tokio"`; `compose` is async.
- Verified: workspace check/clippy/test clean with `--all-features`.
