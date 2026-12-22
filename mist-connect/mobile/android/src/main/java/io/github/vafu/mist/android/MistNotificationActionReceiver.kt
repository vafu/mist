package io.github.vafu.mist.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Routes remote-notification action/discard intents to the process-local bridge. */
public class MistNotificationActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        MistProcessHolder.notificationBridge?.handleNotificationIntent(intent)
    }
}
