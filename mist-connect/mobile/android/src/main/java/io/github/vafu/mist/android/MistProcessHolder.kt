package io.github.vafu.mist.android

import io.github.vafu.mist.kmp.ext.media.android.AndroidRemoteMediaSession
import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationBridge

/** Process-local holders shared by thin platform components in the `:mist` process. */
internal object MistProcessHolder {
    @Volatile
    internal var notificationBridge: AndroidNotificationBridge? = null

    @Volatile
    internal var remoteMediaSession: AndroidRemoteMediaSession? = null
}
