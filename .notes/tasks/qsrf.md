---
title: 2.5 Facade and error-classification tests
tags:
- kind/task
- priority/medium
- status/done
---
2.5 Scope: Tests for the facade contract and startup error classification.

Work:
- Facade-only consumer test (test crate or integration test) builds a local_only runtime through the facade without importing mist-core.
- Unit tests mapping failures (bad DB path, failing secret store, extension attach failure) to StartupError variants.
- Lifecycle tests for 2.3.

Decisions needed:
- D2.5a Test runtime: real local_only runtime with temp dirs vs injectable fake runtime/host. Recommendation: real local_only for facade smoke + fake for error mapping if needed.
- D2.5b Enforcement of 'facade-only / no core leakage': separate minimal test crate compiled in workspace vs cargo deny/grep CI check (overlaps 4.6b).
- D2.5c Test placement: mist-core tests vs new facade crate tests.

Deliverable: passing tests.

## Progress (2026-12-21)

- Added facade-only consumer integration tests in `core/mist/tests/facade.rs` (local runtime construction + storage error classification).
- Startup error classification tests live in `core/mist-core/tests/startup_errors.rs`; lifecycle tests in `core/mist-core/tests/lifecycle.rs`.
- Verified workspace check/clippy/test clean.
