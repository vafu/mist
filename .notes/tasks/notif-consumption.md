---
tags:
- task/746001a9c3794431a13d629338c661df
- note/progress
- task/cec90b7838a04ba69ccc61f7200fd31f
- kind/fleeting
title: Notification consumption and actions
---
# Notification consumption and actions

## Consumption

A notification is "consumed" when the user is done with it: dismissed, or an
action was activated.

- New `NotificationConsumed` control frame (tag 13).
- `NotificationChannel::consume(source, notification)` reports a received
  notification as done. Queued copies are dropped from the outbox before
  delivery; a disconnected peer needs no frame.
- `NotificationChannel::retract(notification)` is the owner-side inverse for a
  local dismissal: pending copies are dropped and delivered ones are removed
  remotely.
- `subscribe_consumed()` / `ConsumedNotification` surface consumed
  notifications to the owning app.
- Core tracks recipients per sent notification and refuses consumption from a
  peer that never received it. Notifications without actions are tracked too;
  the earlier action-only record meant plain notifications could never be
  consumed (caught by the new round-trip test).

## Linux

- `NotificationClosed(reason=2)` from the desktop server reports consumption.
  Other reasons are ignored, so programmatic closes do not bounce back.
- Incoming notifications are tracked even without actions.
- A body click arrives as the synthetic `default` action; it consumes without
  activating.
- Peer consumption closes the local desktop notification.

## Android

- Remote notifications carry a `deleteIntent` that reports dismissal.
- Action taps activate and then consume, and cancel the local copy.
- `onNotificationRemoved` retracts notifications dismissed locally, so peers
  drop their copies.
- When a peer consumes a notification that originated here, the listener
  cancels the Android notification itself.
- Remote notifications use a stable tag plus the shared `0` id; action and
  discard `PendingIntent`s carry their identity in the data URI, because extras
  do not affect `Intent.filterEquals` and every action previously collided on
  one PendingIntent.

## Verified on device

- Pixel dismiss -> desktop copy closed (`HasItems=false`).
- Desktop dismiss -> Pixel copy removed.
- Action activation reaches the owning device with the right notification and
  action ids.

## Open

Desktop action taps cannot complete end to end. The desktop side is
`rsynapse`, and libnotify only accepts `ActionInvoked` from the notification
server's own bus connection; a re-emitted signal with the correct id is ignored
(verified). `rsynapse` exposes `org.rsynapse.Notifications1` from the server
connection, so an `InvokeAction(id, key)` method there is the right hook.
