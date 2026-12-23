---
title: Fix Mist KMP platform bridge verification findings
tags:
- priority/high
- status/todo
- kind/task
---
Follow-up from subagent audit of HEAD 2a3362a:
- High: consumed notifications must cancel the originating local Android notification via stored StatusBarNotification key (bridge currently only cancels displayed remote copy).
- High: thin :mist components (listener service, action receiver, media button receiver) drop events when MistRuntimeService is not running; restore cold-start wake/queue routing.
- Medium: media eventsFlow terminates on MediaException.Lagged instead of continuing/resyncing.
- Medium: AndroidClipboard.applyIncoming stops permanently on one failed apply; isolate per-item failures and continue.
- Medium (pre-existing but SDK surface): AndroidKeystoreSecretStore misclassifies ProviderException during decrypt/set and constructor load failures; align with Unavailable/Corrupt/Failed contract.
- Low: cancel displayed remote notification even if activate fails; hardcoded Mist presentation defaults; unused clipboard Gradle deps; stale mobile README notification wording; notification activation/consumed app-surface decision.
- Manual device smoke not run.