package io.github.vafu.mist.android

import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationBridge
import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationListenerService

/** Thin app listener component in the `:mist` process. */
public class MistNotificationListenerService : AndroidNotificationListenerService() {
    override fun notificationBridge(): AndroidNotificationBridge? =
        MistProcessHolder.notificationBridge
}
