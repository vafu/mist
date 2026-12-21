---
title: 2.4 Migrate FFI and Linux consumers to facade
tags:
- kind/task
- priority/medium
- status/done
---
2.4 Scope: Update mist-connect-ffi and mist-connect-linux (and tests) to import runtime builder/errors from the facade only; delete duplicate FFI StartupError and its lossy From mapping.

Work:
- FFI uses the shared StartupError from SDK/facade; update UniFFI configs/bindings as needed.
- Linux mistd uses facade MistFactory/MistRuntime/StartupError.
- Ensure no consumer imports mist_core.

Decisions needed:
- D2.4a Backward compatibility: keep old exported type/function names in Kotlin bindings or accept a breaking API bump?
- D2.4b UniFFI namespace/package for StartupError (io.github.vafu.mist.sdk vs mist.connect) and generated Kotlin exception/catch impact.
- D2.4c Must Linux/FFI have zero mist-core dependency (including tests), or are there documented low-level exceptions?

Deliverable: consumers migrated; no mist_core import in FFI/Linux non-test code; check/bindgen clean.

## Progress (2026-12-21)

- FFI and Linux crates now depend on the `mist` facade instead of `mist-core`; no `mist_core` imports remain in `mist-connect`.
- FFI uses the shared SDK `StartupError`/`ShutdownError`; duplicate FFI error type and lossy `From` conversion are gone.
- Regenerated UniFFI bindings and verified Android `:android:compileDebugKotlin`; workspace check/clippy/test clean.
