---
title: 4.4 Channel response/error envelope
tags:
- kind/task
- priority/medium
- status/done
---
4.4 Scope: Replace stringly request errors with an explicit status/error envelope so Host::request distinguishes application errors from transport failures.

Findings: core channel dispatch writes reason.as_bytes() as the response on Err; ChannelHandler::handle_request returns Result<Vec<u8>, String>; Host::request cannot distinguish peer rejection/error from payload bytes; handle_frame errors are ignored.

Work:
- Define an SDK error/response envelope (status code + optional message/payload) used on bi streams.
- Update ChannelHandler signature and Host::request error type; update all extension handlers and the vault request path.
- Define one-way handle_frame error reporting/logging.

Decisions needed:
- D4.4a Wire format: status-prefixed binary frame (version/status+payload), protobuf envelope, or stream close/stop code? Must allow versioning; is core allowed to inspect the envelope (currently payload-agnostic; envelope is SDK-level generic)?
- D4.4b Backward compatibility: bump channel ALPN version (mist/ch/2/<name>) vs keep v1 and dual-decode vs break (all peers update together)? Decide migration.
- D4.4c Error taxonomy: typed ChannelError { code, message, details? } vs enum variants; map codes to HostError variants (RemoteRejected/InvalidRequest/Unsupported/etc.).
- D4.4d One-way frames: return/log errors, add an error frame back, or keep best-effort with a logging hook?

Deliverable: envelope + updated extensions + tests for ok/error/transport distinction.

## Progress (2026-12-21)

- Bumped channel ALPN to `mist/ch/2/<name>` and added SDK `ChannelErrorCode`/`ChannelError`/`ChannelResponse` with `encode_channel_response`/`decode_channel_response` (versioned status envelope).
- `ChannelHandler::handle_frame`/`handle_request` now return typed `ChannelError`; core writes explicit Ok/Err envelopes and logs one-way frame rejections. `Host::request` decodes envelopes and returns new `HostError::RemoteError { channel, code, message }` distinct from transport errors.
- Updated all extension handlers and added envelope round-trip/invalid-input tests plus core decode-response tests. Updated docs.
- Verified workspace check/clippy/test.
