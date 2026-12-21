---
title: 2.3 Extension lifecycle guards and shutdown error reporting
tags:
- kind/task
- priority/medium
- status/done
---
2.3 Scope: Harden MistRuntime attach/shutdown lifecycle.

Findings: attach_extension does not guard duplicate attach or attach after shutdown; shutdown logs extension failures to stderr only.

Work:
- Track runtime state (running/closing/closed); reject attach after shutdown begins; define duplicate extension behavior.
- Replace stderr logging in shutdown with structured error reporting while still shutting down all extensions and the endpoint.

Decisions needed:
- D2.3a Duplicate attach: error vs idempotent no-op vs allow same extension twice? Decide identity rule (Arc pointer vs extension id/descriptor).
- D2.3b Attach after shutdown: return HostError::Closed (already exists) vs StartupError? Make attach_extension return a typed error.
- D2.3c Shutdown signature: keep async fn shutdown(&self) with log/callback, or change to async fn shutdown(&self) -> Result<(), ShutdownError> collecting all failures? UniFFI/mobile implications.
- D2.3d Ordering: keep reverse attach order; confirm a failing extension shutdown still lets later extensions shut down (current behavior).

Deliverable: lifecycle guards + error reporting + tests.

## Progress (2026-12-21)

- MistRuntime now tracks lifecycle (Running/ShuttingDown/Closed): attach after shutdown returns `HostError::Closed`, duplicate extension ids return `HostError::AlreadyAttached`, shutdown is serialized/idempotent, continues through failures, and returns `ShutdownError::Extension` with all failures.
- FFI/Linux/test callers updated for the result-returning shutdown; added lifecycle tests covering duplicates, post-shutdown attach, idempotence, and failure collection.
- Verified workspace check/clippy/test.
