package io.github.vafu.mist.kmp.ext.notifications

import io.github.vafu.mist.ext.notifications.ActivatedNotificationAction
import io.github.vafu.mist.ext.notifications.ConsumedNotification
import io.github.vafu.mist.ext.notifications.NotificationException
import io.github.vafu.mist.ext.notifications.ReceivedNotification
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow

/** Collects received notifications until the stream closes. */
public fun MistNotifications.receivedFlow(): Flow<ReceivedNotification> = flow {
    val stream = subscribe()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: NotificationException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}

/** Collects notification action activations until the stream closes. */
public fun MistNotifications.activatedFlow(): Flow<ActivatedNotificationAction> = flow {
    val stream = subscribeActivations()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: NotificationException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}

/** Collects notifications consumed by peers until the stream closes. */
public fun MistNotifications.consumedFlow(): Flow<ConsumedNotification> = flow {
    val stream = subscribeConsumed()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: NotificationException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}
