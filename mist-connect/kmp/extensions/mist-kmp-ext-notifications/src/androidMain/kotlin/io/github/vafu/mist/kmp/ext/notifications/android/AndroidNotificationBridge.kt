package io.github.vafu.mist.kmp.ext.notifications.android

import android.app.Notification as AndroidNotification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.drawable.BitmapDrawable
import android.graphics.drawable.Drawable
import android.net.Uri
import android.os.Bundle
import android.service.notification.StatusBarNotification
import android.util.Log
import androidx.annotation.DrawableRes
import io.github.vafu.mist.ext.notifications.ConsumedNotification
import io.github.vafu.mist.ext.notifications.Notification as MistNotification
import io.github.vafu.mist.ext.notifications.NotificationAction
import io.github.vafu.mist.ext.notifications.NotificationImage
import io.github.vafu.mist.ext.notifications.NotificationKind
import io.github.vafu.mist.ext.notifications.ReceivedNotification
import io.github.vafu.mist.kmp.ext.notifications.MistNotifications
import io.github.vafu.mist.kmp.ext.notifications.consumedFlow
import io.github.vafu.mist.kmp.ext.notifications.receivedFlow
import java.io.ByteArrayOutputStream
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Channel identifiers and labels used for received Mist notifications. */
public data class AndroidNotificationChannels(
    public val defaultId: String,
    public val defaultName: String,
    public val silentId: String,
    public val silentName: String,
    public val importance: Int = NotificationManager.IMPORTANCE_DEFAULT,
)

/** App-owned presentation configuration for [AndroidNotificationBridge]. */
public data class AndroidNotificationConfig(
    @DrawableRes public val smallIcon: Int,
    public val channels: AndroidNotificationChannels,
    public val actionReceiver: Class<out BroadcastReceiver>,
    public val contentIntent: (ReceivedNotification) -> PendingIntent?,
    public val filterIncoming: (StatusBarNotification) -> Boolean = { true },
)

/**
 * Android notification capture and presentation bridge.
 *
 * The bridge owns platform mapping, image caching, action intents, and the
 * notification lifecycle. The app owns channel names/icons, permission UX,
 * manifest components, and the process that hosts this bridge.
 */
public class AndroidNotificationBridge public constructor(
    context: Context,
    private val notifications: MistNotifications,
    private val config: AndroidNotificationConfig,
) {
    private val appContext: Context = context.applicationContext
    private val lock: Any = Any()
    private val forwarded: MutableSet<String> = mutableSetOf()
    private val keys: MutableMap<String, String> = mutableMapOf()
    private val jobs: MutableList<Job> = mutableListOf()

    @Volatile
    private var started: Boolean = false

    @Volatile
    private var scope: CoroutineScope? = null

    /** Creates channels and subscribes to received and consumed streams. */
    public fun start(scope: CoroutineScope) {
        synchronized(lock) {
            if (started) return
            started = true
            this.scope = scope
            createChannels()
            jobs += scope.launch {
                try {
                    notifications.receivedFlow().collect { received ->
                        postRemote(received)
                    }
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Throwable) {
                    Log.e(TAG, "Notification receive stream stopped", error)
                }
            }
            jobs += scope.launch {
                try {
                    notifications.consumedFlow().collect { consumed ->
                        cancelDisplayed(consumed.notificationId)
                    }
                } catch (error: CancellationException) {
                    throw error
                } catch (error: Throwable) {
                    Log.w(TAG, "Notification consumed stream stopped", error)
                }
            }
        }
    }

    /** Cancels bridge stream collectors. */
    public fun close() {
        synchronized(lock) {
            started = false
            scope = null
            jobs.forEach { it.cancel() }
            jobs.clear()
        }
    }

    /** Forwards a posted Android notification to selected peers. */
    public fun onNotificationPosted(status: StatusBarNotification) {
        val posted = status.notification
        if (status.packageName == appContext.packageName ||
            posted.flags and AndroidNotification.FLAG_GROUP_SUMMARY != 0 ||
            !config.filterIncoming(status)
        ) {
            return
        }
        val extras = posted.extras
        val title = extras.getCharSequence(AndroidNotification.EXTRA_TITLE)?.toString().orEmpty()
        val body = extras.getCharSequence(AndroidNotification.EXTRA_BIG_TEXT)?.toString()
            ?: extras.getCharSequence(AndroidNotification.EXTRA_TEXT)?.toString().orEmpty()
        if (title.isBlank() && body.isBlank()) {
            return
        }
        val notificationId = notificationIdFor(status)
        val activeScope = synchronized(lock) {
            val current = scope ?: return
            forwarded.add(notificationId)
            keys[notificationId] = status.key
            current
        }
        activeScope.launch {
            try {
                notifications.push(mapNotification(status), emptyList())
            } catch (error: CancellationException) {
                throw error
            } catch (error: Throwable) {
                Log.e(TAG, "Could not forward Android notification through Mist", error)
                synchronized(lock) {
                    forwarded.remove(notificationId)
                    keys.remove(notificationId)
                }
            }
        }
    }

    /** Reports removal of a forwarded notification and cancels any displayed peer copy. */
    public fun onNotificationRemoved(status: StatusBarNotification) {
        val notificationId = notificationIdFor(status)
        val activeScope = synchronized(lock) {
            if (!forwarded.remove(notificationId)) return
            keys.remove(notificationId)
            scope
        }
        cancelDisplayed(notificationId)
        if (activeScope == null) return
        activeScope.launch {
            try {
                notifications.retract(notificationId)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Throwable) {
                Log.w(TAG, "Could not report discarded Android notification", error)
            }
        }
    }

    /** Handles an action or discard intent built by this bridge. */
    public fun handleNotificationIntent(intent: Intent) {
        if (intent.action != ACTION_NOTIFICATION) return
        val kind = intent.getStringExtra(EXTRA_KIND) ?: return
        val sourceEndpointId = intent.getStringExtra(EXTRA_ENDPOINT) ?: return
        val notificationId = intent.getStringExtra(EXTRA_NOTIFICATION_ID) ?: return
        val actionId = intent.getStringExtra(EXTRA_ACTION_ID)
        val activeScope = synchronized(lock) { scope } ?: return
        activeScope.launch {
            try {
                when (kind) {
                    KIND_ACTION -> {
                        val action = actionId ?: return@launch
                        notifications.activate(sourceEndpointId, notificationId, action)
                        cancelDisplayed(notificationId)
                    }
                    KIND_DISCARD -> {
                        notifications.consume(sourceEndpointId, notificationId)
                        cancelDisplayed(notificationId)
                    }
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Throwable) {
                Log.w(TAG, "Mist runtime rejected a notification event: ${error.message}", error)
            }
        }
    }

    private fun createChannels() {
        val manager = appContext.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(
                config.channels.defaultId,
                config.channels.defaultName,
                config.channels.importance,
            ),
        )
        manager.createNotificationChannel(
            NotificationChannel(
                config.channels.silentId,
                config.channels.silentName,
                NotificationManager.IMPORTANCE_LOW,
            ),
        )
    }

    private fun mapNotification(status: StatusBarNotification): MistNotification {
        val posted = status.notification
        val extras = posted.extras
        val title = extras.getCharSequence(AndroidNotification.EXTRA_TITLE)?.toString().orEmpty()
        val body = extras.getCharSequence(AndroidNotification.EXTRA_BIG_TEXT)?.toString()
            ?: extras.getCharSequence(AndroidNotification.EXTRA_TEXT)?.toString().orEmpty()
        val applicationName = runCatching {
            val info = appContext.packageManager.getApplicationInfo(status.packageName, 0)
            appContext.packageManager.getApplicationLabel(info).toString()
        }.getOrDefault(status.packageName)
        return MistNotification(
            id = notificationIdFor(status),
            application = applicationName,
            title = title,
            body = body,
            timestampMs = status.postTime,
            silent = false,
            kind = status.notificationKind(),
            appIcon = status.smallIconImage(appContext),
            image = status.largeImage(appContext),
            actions = status.notificationActions(),
        )
    }

    private fun postRemote(received: ReceivedNotification) {
        val notification = received.notification
        val channelId = if (notification.silent) {
            config.channels.silentId
        } else {
            config.channels.defaultId
        }
        val builder = AndroidNotification.Builder(appContext, channelId)
            .setSmallIcon(config.smallIcon)
            .setContentTitle(notification.title)
            .setContentText(notification.body)
            .setSubText(
                "${notification.application} · ${received.sourceDevice.displayName}",
            )
            .setAutoCancel(true)
            .setDeleteIntent(
                notificationIntent(
                    KIND_DISCARD,
                    received.sourceEndpointId,
                    notification.id,
                    null,
                ),
            )
        config.contentIntent(received)?.let(builder::setContentIntent)
        val icon = notification.appIcon?.loadBitmap()
        val image = notification.image?.loadBitmap()
        if (icon != null) {
            builder.setLargeIcon(icon)
        }
        if (image != null) {
            builder.setLargeIcon(image)
            builder.setStyle(
                AndroidNotification.BigPictureStyle().bigPicture(image),
            )
        }
        for (action in notification.actions) {
            builder.addAction(
                AndroidNotification.Action.Builder(
                    null,
                    action.label,
                    notificationIntent(
                        KIND_ACTION,
                        received.sourceEndpointId,
                        notification.id,
                        action.id,
                    ),
                ).build(),
            )
        }
        runCatching {
            appContext.getSystemService(NotificationManager::class.java).notify(
                notificationTagFor(notification.id),
                REMOTE_NOTIFICATION_ID,
                builder.build(),
            )
        }.onFailure { Log.e(TAG, "Could not show remote notification", it) }
    }

    private fun notificationIntent(
        kind: String,
        sourceEndpointId: String,
        notificationId: String,
        actionId: String?,
    ): PendingIntent {
        val identity = Uri.Builder()
            .scheme(ACTION_URI_SCHEME)
            .authority(sourceEndpointId)
            .appendPath(kind)
            .appendPath(notificationId)
            .apply { if (actionId != null) appendPath(actionId) }
            .build()
        val intent = Intent(appContext, config.actionReceiver).apply {
            action = ACTION_NOTIFICATION
            data = identity
            putExtra(EXTRA_KIND, kind)
            putExtra(EXTRA_ENDPOINT, sourceEndpointId)
            putExtra(EXTRA_NOTIFICATION_ID, notificationId)
            if (actionId != null) {
                putExtra(EXTRA_ACTION_ID, actionId)
            }
        }
        val requestCode =
            (sourceEndpointId + kind + notificationId + (actionId ?: "")).hashCode()
        return PendingIntent.getBroadcast(
            appContext,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    private fun cancelDisplayed(notificationId: String) {
        runCatching {
            appContext.getSystemService(NotificationManager::class.java)
                .cancel(notificationTagFor(notificationId), REMOTE_NOTIFICATION_ID)
        }
    }

    private fun notificationIdFor(status: StatusBarNotification): String =
        "${status.packageName}:${status.tag.orEmpty()}:${status.id}"

    private fun notificationTagFor(notificationId: String): String =
        "$REMOTE_NOTIFICATION_TAG_PREFIX$notificationId"

    private companion object {
        const val TAG = "MistNotificationBridge"
        const val ACTION_NOTIFICATION = "io.github.vafu.mist.kmp.action.NOTIFICATION"
        const val ACTION_URI_SCHEME = "mist-notification-kmp"
        const val EXTRA_KIND = "kind"
        const val EXTRA_ENDPOINT = "endpoint"
        const val EXTRA_NOTIFICATION_ID = "notification_id"
        const val EXTRA_ACTION_ID = "action_id"
        const val KIND_ACTION = "action"
        const val KIND_DISCARD = "discard"
        const val REMOTE_NOTIFICATION_ID = 1
        const val REMOTE_NOTIFICATION_TAG_PREFIX = "mist:"
    }
}

private fun StatusBarNotification.notificationKind(): NotificationKind {
    val posted = notification
    if (posted.extras?.containsKey(AndroidNotification.EXTRA_MEDIA_SESSION) == true ||
        posted.category == AndroidNotification.CATEGORY_TRANSPORT
    ) {
        return NotificationKind.MEDIA
    }
    return NotificationKind.MESSAGE
}

private fun StatusBarNotification.notificationActions(): List<NotificationAction> {
    val posted = notification
    val actions = posted.actions ?: return emptyList()
    return actions
        .mapIndexedNotNull { index, action ->
            val label = action.title?.toString().orEmpty()
            if (label.isBlank()) return@mapIndexedNotNull null
            NotificationAction(id = "a$index", label = label)
        }
        .take(MAX_ACTIONS)
}

private fun StatusBarNotification.smallIconImage(context: Context): NotificationImage? {
    val icon = notification.smallIcon ?: return null
    val drawable = runCatching { icon.loadDrawable(context) }.getOrNull() ?: return null
    return drawable.toPng(context, "icon")
}

private fun StatusBarNotification.largeImage(context: Context): NotificationImage? {
    val extras = notification.extras ?: return null
    val bitmap = runCatching {
        extras.bitmap(AndroidNotification.EXTRA_PICTURE)
            ?: extras.bitmap(AndroidNotification.EXTRA_LARGE_ICON)
    }.getOrNull() ?: return null
    return bitmap.toPng(context, "image")
}

@Suppress("DEPRECATION")
private fun Bundle.bitmap(key: String): Bitmap? {
    return getParcelable(key) as? Bitmap
}

private fun Drawable.toPng(context: Context, kind: String): NotificationImage? =
    runCatching {
        val bitmap = if (this is BitmapDrawable && bitmap != null) {
            bitmap
        } else {
            val width = intrinsicWidth.coerceAtLeast(1)
            val height = intrinsicHeight.coerceAtLeast(1)
            Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).also { canvas ->
                setBounds(0, 0, width, height)
                draw(Canvas(canvas))
            }
        }
        bitmap.toPng(context, kind)
    }.onFailure { Log.w(TAG_IMAGES, "could not encode $kind", it) }.getOrNull()

private fun Bitmap.toPng(context: Context, kind: String): NotificationImage? =
    runCatching {
        val directory = File(context.cacheDir, "mist/notification-images").apply { mkdirs() }
        val file = File(directory, "$kind-${System.currentTimeMillis()}.png")
        ByteArrayOutputStream().use { output ->
            compress(Bitmap.CompressFormat.PNG, 100, output)
            file.writeBytes(output.toByteArray())
        }
        NotificationImage("image/png", file.absolutePath)
    }.onFailure { Log.w(TAG_IMAGES, "could not write $kind", it) }.getOrNull()

private fun NotificationImage.loadBitmap(): Bitmap? =
    runCatching { BitmapFactory.decodeFile(path) }.getOrNull()

private const val MAX_ACTIONS = 3
private const val TAG_IMAGES = "MistNotificationImages"
