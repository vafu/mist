---
title: 1.4 Remove global executors from SDK and FFI
tags:
- kind/task
- priority/medium
- status/todo
---
1.4 Scope: Remove global executors from SDK and FFI.
- Delete core/mist-sdk/src/executor.rs and `pub mod executor;` in lib.rs (zero callers). SDK exposes async traits only; no knowledge of runtime.
- FFI: remove shared_runtime()/futures_block_on(); exported async constructors await factory.create().await directly. Verify uniffi tokio feature for async support.
- User decision (m03548): yes, sdk should not know about runtime.
Deliverable: no OnceLock runtime in sdk/ffi; cargo check workspace.