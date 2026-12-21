---
title: 1.3 Linux daemon uses AppConfig; centralize Linux app identity
tags:
- kind/task
- priority/medium
- status/todo
---
1.3 Scope: Linux daemon uses AppConfig; centralize Linux app identity.
- mistd builds AppConfig once (state dir from XDG_STATE_HOME/HOME, secret namespace from MIST_SECRET_SERVICE default, app id default); dedupe state_directory() (mistd.rs:348,422).
- Centralize Linux app identity constants (bus name, object path, MPRIS prefix/player name, notification app name + ID prefix, local_device_info fallback) in mist-connect/linux; no multi-instance mist-connect needed (user decision m03548) — single Mist app daemon, but multiple apps using mist-sdk must get their own AppConfig.
- D-Bus interface name stays static (zbus literal macro); document that limit.
Deliverable: mistd.rs uses AppConfig; lint clean.