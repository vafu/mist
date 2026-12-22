package io.github.vafu.mist.kmp.ext.notifications.android

import android.Manifest
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.provider.Settings
import android.service.notification.NotificationListenerService

/** Permission checks and settings navigation for the Android notification bridge. */
public object AndroidNotificationAccess {
    public fun isPostingGranted(context: Context): Boolean =
        Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) ==
            PackageManager.PERMISSION_GRANTED

    public fun isListenerGranted(
        context: Context,
        serviceClass: Class<out NotificationListenerService>,
    ): Boolean {
        val component = ComponentName(context, serviceClass)
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O_MR1) {
            context.getSystemService(NotificationManager::class.java)
                .isNotificationListenerAccessGranted(component)
        } else {
            Settings.Secure.getString(
                context.contentResolver,
                "enabled_notification_listeners",
            )
                ?.split(':')
                ?.mapNotNull(ComponentName::unflattenFromString)
                ?.any { it == component } == true
        }
    }

    public fun listenerSettingsIntent(): Intent =
        Intent(Settings.ACTION_NOTIFICATION_LISTENER_SETTINGS)
}
