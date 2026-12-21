---
title: 1.5 Isolation tests with injected secret stores
tags:
- kind/task
- priority/medium
- status/done
---
1.5 Scope: Isolation tests with injected secret stores.
- Integration test in core/mist-core/tests: two runtimes in one process with distinct AppConfig + injected test secret stores get distinct endpoint identities, separate state dirs/DBs, and independent secrets (namespaces not mixed).
- User decision (m03548): option a (injectable secrets()) — no extra platform/D-Bus test path.
Deliverable: passing test; dev-deps bytes/tempfile.

## Progress (2026-12-21)

- Added `core/mist-core/tests/isolation.rs` with an in-memory `SecretStore` fixture: two runtimes in one process with distinct `AppConfig` + injected stores get distinct endpoint IDs, separate state DBs, and isolated device identities/secrets.
- `local_only()` no longer clears an explicitly injected secret store.
- Verified: workspace check/clippy/test clean; isolation test passes.
