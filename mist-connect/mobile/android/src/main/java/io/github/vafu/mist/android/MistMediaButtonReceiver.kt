package io.github.vafu.mist.android

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Routes hardware/lockscreen media buttons and media notification actions to the SDK bridge. */
public class MistMediaButtonReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        MistProcessHolder.remoteMediaSession?.handleIntent(intent)
    }
}
