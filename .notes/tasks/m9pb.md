---
title: 3.5 Linux daemon uses shared bundle; named D-Bus row types
tags:
- kind/task
- priority/medium
- status/done
---
3.5 Scope: Remove duplicated composition in mistd, adopt the shared bundle, and replace positional D-Bus row tuples with named types (or document why not).

Work:
- mistd builds AppConfig/bundle once; attaches extensions through the shared bundle; preserves media provider + files inbox behavior.
- Linux App holds service handles + runtime (no duplicate extension fields, no into_handle).
- Refactor D-Bus 7/9-tuples into named structs/records if wire-compatible.

Decisions needed:
- D3.5a D-Bus wire compatibility: keep existing tuple signatures (CLI/other consumers?) and only add Rust named aliases vs change D-Bus signatures to named structs (breaking clients)? Check mist-connect/linux CLI consumers.
- D3.5b Linux bundle config parity: inbox enabled, media provider injected, notifications app name/IDs (ties to 1.3 centralized identity); defaults vs configurable.
- D3.5c Should Linux and FFI share the exact default bundle or support per-consumer presets (e.g., bundle::linux() vs bundle::full())?

Deliverable: mistd on shared bundle + typed rows; tests/check clean.

## Progress (2026-12-21)

- `mistd` uses the shared `mist-bundle` full composition (state dir from `AppConfig`, files inbox `state/inbox`, MPRIS media provider when available, platform secrets enabled), preserving prior behavior.
- D-Bus row tuples retained for wire compatibility with `io.github.vafu.Mist1` clients; documented the decision in `mist-connect/linux/src/lib.rs`.
- Added pure-helper unit tests for Linux state-directory resolution and secret namespace defaults/overrides.
- Verified workspace check/clippy/test.
