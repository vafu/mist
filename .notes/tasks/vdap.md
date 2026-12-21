---
title: 1.3 Linux daemon uses AppConfig; centralize Linux app identity
tags:
- kind/task
- priority/medium
- status/done
---
1.3 Scope: Linux daemon uses AppConfig; centralize Linux app identity.
- mistd builds AppConfig once (state dir from XDG_STATE_HOME/HOME, secret namespace from MIST_SECRET_SERVICE default, app id default); dedupe state_directory() (mistd.rs:348,422).
- Centralize Linux app identity constants (bus name, object path, MPRIS prefix/player name, notification app name + ID prefix, local_device_info fallback) in mist-connect/linux; no multi-instance mist-connect needed (user decision m03548) — single Mist app daemon, but multiple apps using mist-sdk must get their own AppConfig.
- D-Bus interface name stays static (zbus literal macro); document that limit.
Deliverable: mistd.rs uses AppConfig; lint clean.

## Progress (2026-12-21)

- Added `mist-connect/linux/src/identity.rs` centralizing app id, D-Bus names, MPRIS prefixes/player names, notification app name/id prefix, hostname fallback, state-directory resolution, and env-based AppConfig construction.
- `mistd` now builds `AppConfig` once, passes it to `MistFactory`, calls `platform_secrets()`, and no longer computes the state directory twice; D-Bus interface literal documented as required by `zbus`.
- Verified: workspace check/clippy/test clean.
