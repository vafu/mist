---
title: 'Mist SDK facade: runtime builder and StartupError in SDK contract'
tags:
- kind/task
- priority/medium
- status/done
---
Review finding 2 (mist-sdk review): runtime construction API lives in `mist-core`, not `mist-sdk`; consumers must depend on concrete core internals.

Findings:
- `mist-connect/ffi/src/lib.rs:6` and `mist-connect/linux/src/bin/mistd.rs:10` both import `mist_core::host::{MistFactory, MistRuntime}`; an app cannot embed Mist by depending on the SDK contract crate alone.
- FFI re-declares `StartupError` (`ffi/src/lib.rs:17-36`) because `mist_core::host::StartupError` (`host.rs:21-31`) is not part of the SDK; map loses detail and composition failures are misclassified as `StartupError::Bind` (`host.rs:116-123`) — add an `Extension { name, source }` variant.
- `MistRuntime::shutdown()` logs extension failures to stderr (`runtime/mod.rs:699-709`); `attach_extension` doesn't guard duplicate attach after shutdown.

Goal: a stable facade (in `mist-sdk` or a thin `mist` facade crate) exposes runtime construction/builder + errors so embedding apps depend only on the SDK contract + selected extensions.

Plan:
- Move or re-export `MistFactory`/builder/`MistRuntime`/`StartupError` behind the SDK facade; classify storage/secret/executor/bind/extension errors properly.
- Stop re-declaring `StartupError` in ffi; export the SDK error type through UniFFI.
- Keep `mist-core` private; consumers import through SDK/facade only.
- Tests: facade-only consumer test using a fake/local runtime; error classification unit tests.
- [[tasks/mlom]]
- [[tasks/7pgx]]
- [[tasks/coc6]]
- [[tasks/adgg]]
- [[tasks/qsrf]]

## Progress (2026-12-21)

- All subtasks 2.1–2.5 completed: `mist` facade crate, shared SDK `StartupError` classification, extension lifecycle guards/shutdown errors, FFI/Linux migration off `mist-core`, and facade/error tests.
- Verified workspace check/clippy/test and Android `:android:compileDebugKotlin`.
