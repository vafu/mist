---
title: Mist durable delivery and notification outbox
tags:
- priority/medium
- status/todo
- kind/task
---
Separate Mist workstream from the Sich architecture handoff (2026-12-22), section 8.

Requirements:
- Preserve existing best-effort and reliable sends; add opt-in durable delivery to the existing Mist Host interface.
- Mist Core assigns stable IDs, persists per-peer outgoing messages, retries across reconnects/restarts, validates acknowledgments, and deduplicates.
- Receiving extension acknowledges successful processing explicitly. Use idempotent notification identifiers for safe replay when an acknowledgment is lost.
- User reading and user approval are independent actions; user reading is not task completion/approval.
- Expiration and cancellation are proposals needing a decision.
- Sich consumes only the notification extension; a durable notification outbox does not require a chat event journal.
- Verify offline delivery, sender and receiver restarts, lost and repeated acknowledgments, wrong-peer rejection, and no duplicate visible alert. Keep reusable implementation in Mist.