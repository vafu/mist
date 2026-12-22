package io.github.vafu.mist.kmp.ext.notifications.android

import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification

/** Base listener service that delegates notification capture to an app-provided bridge. */
public abstract class AndroidNotificationListenerService : NotificationListenerService() {
    protected abstract fun notificationBridge(): AndroidNotificationBridge?

    final override fun onNotificationPosted(status: StatusBarNotification) {
        notificationBridge()?.onNotificationPosted(status)
    }

    final override fun onNotificationRemoved(status: StatusBarNotification) {
        notificationBridge()?.onNotificationRemoved(status)
    }
}
