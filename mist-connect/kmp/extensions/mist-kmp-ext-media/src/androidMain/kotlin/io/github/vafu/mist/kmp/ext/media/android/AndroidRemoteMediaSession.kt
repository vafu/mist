package io.github.vafu.mist.kmp.ext.media.android

import android.app.Notification as AndroidNotification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.media.MediaMetadata as PlatformMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.KeyEvent
import androidx.annotation.DrawableRes
import io.github.vafu.mist.ext.media.MediaCommand
import io.github.vafu.mist.ext.media.MediaOrigin
import io.github.vafu.mist.ext.media.MediaPlayer
import io.github.vafu.mist.ext.media.PlaybackStatus
import io.github.vafu.mist.kmp.ext.media.MistMedia
import io.github.vafu.mist.kmp.ext.media.eventsFlow
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** App-owned branding and routing configuration for [AndroidRemoteMediaSession]. */
public data class AndroidMediaSessionConfig(
    public val channelId: String,
    public val channelName: String,
    @DrawableRes public val smallIcon: Int,
    public val notificationId: Int,
    public val mediaReceiver: Class<out BroadcastReceiver>,
    public val channelImportance: Int = NotificationManager.IMPORTANCE_LOW,
    public val sessionName: String = "Mist",
    public val contentIntent: (MediaPlayer) -> PendingIntent? = { null },
    public val subText: (MediaPlayer) -> String = { it.device.displayName },
    public val selectPlayer: (List<MediaPlayer>) -> MediaPlayer? = { players ->
        val remote = players.filter { it.origin == MediaOrigin.REMOTE }
        remote.firstOrNull { it.status == PlaybackStatus.PLAYING } ?: remote.firstOrNull()
    },
)

/**
 * Exposes remote Mist media players as a local Android MediaSession and media
 * notification.
 */
public class AndroidRemoteMediaSession public constructor(
    context: Context,
    private val media: MistMedia,
    private val config: AndroidMediaSessionConfig,
) {
    private val appContext: Context = context.applicationContext
    private val mainHandler: Handler = Handler(Looper.getMainLooper())
    private var session: MediaSession? = null

    @Volatile
    private var current: MediaPlayer? = null

    @Volatile
    private var scope: CoroutineScope? = null

    @Volatile
    private var started: Boolean = false

    private var streamJob: Job? = null

    private val callback = object : MediaSession.Callback() {
        override fun onPlay() = dispatchCommand(MediaCommand.PLAY)
        override fun onPause() = dispatchCommand(MediaCommand.PAUSE)
        override fun onStop() = dispatchCommand(MediaCommand.STOP)
        override fun onSkipToNext() = dispatchCommand(MediaCommand.NEXT)
        override fun onSkipToPrevious() = dispatchCommand(MediaCommand.PREVIOUS)
        override fun onPlayFromMediaId(mediaId: String?, extras: android.os.Bundle?) =
            dispatchCommand(MediaCommand.PLAY)
    }

    /** Starts the local MediaSession and subscribes to remote player updates. */
    public fun start(scope: CoroutineScope) {
        if (started) return
        started = true
        this.scope = scope
        createChannel()
        mainHandler.post {
            val created = MediaSession(appContext, config.sessionName)
            session = created
            created.setCallback(callback, mainHandler)
            created.setMediaButtonReceiver(mediaButtonReceiverIntent())
        }
        update(media.list())
        streamJob = scope.launch {
            try {
                media.eventsFlow().collect { update(media.list()) }
            } catch (error: CancellationException) {
                throw error
            } catch (error: Throwable) {
                Log.w(TAG, "Media event stream stopped", error)
            }
        }
    }

    /** Releases the MediaSession, its notification, and stream collector. */
    public fun close() {
        started = false
        scope = null
        streamJob?.cancel()
        streamJob = null
        current = null
        mainHandler.post {
            val active = session
            session = null
            if (active != null) {
                active.isActive = false
                active.release()
            }
            cancelNotification()
        }
    }

    /** Returns the remote player currently represented by the session. */
    public fun currentPlayerId(): String? = current?.id

    /** Handles media-button and notification-action intents from the app receiver. */
    public fun handleIntent(intent: Intent) {
        when (intent.action) {
            Intent.ACTION_MEDIA_BUTTON -> handleMediaButton(intent)
            ACTION_REMOTE_COMMAND -> {
                val command = runCatching {
                    MediaCommand.valueOf(intent.getStringExtra(EXTRA_COMMAND).orEmpty())
                }.getOrNull() ?: return
                dispatchCommand(command)
            }
        }
    }

    /** Updates the session to reflect the current Mist media players. */
    public fun update(players: List<MediaPlayer>) {
        val next = config.selectPlayer(players)
        if (next == null) {
            current = null
            mainHandler.post {
                session?.isActive = false
                cancelNotification()
            }
            return
        }
        current = next
        mainHandler.post {
            val active = session ?: return@post
            active.setMetadata(next.toPlatformMetadata())
            active.setPlaybackState(next.toPlaybackState())
            active.isActive = true
            postNotification(active, next)
        }
    }

    private fun dispatchCommand(command: MediaCommand) {
        val player = current ?: return
        val activeScope = scope
        if (activeScope == null) {
            Log.w(TAG, "Remote media action arrived before bridge start")
            return
        }
        activeScope.launch {
            runCatching { media.command(player.id, command) }
                .onFailure { Log.w(TAG, "Could not send media command", it) }
        }
    }

    private fun handleMediaButton(intent: Intent) {
        val event = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT, KeyEvent::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_KEY_EVENT)
        } ?: return
        if (event.action != KeyEvent.ACTION_DOWN) return
        val command = when (event.keyCode) {
            KeyEvent.KEYCODE_MEDIA_PLAY -> MediaCommand.PLAY
            KeyEvent.KEYCODE_MEDIA_PAUSE -> MediaCommand.PAUSE
            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> MediaCommand.PLAY_PAUSE
            KeyEvent.KEYCODE_MEDIA_NEXT -> MediaCommand.NEXT
            KeyEvent.KEYCODE_MEDIA_PREVIOUS -> MediaCommand.PREVIOUS
            KeyEvent.KEYCODE_MEDIA_STOP -> MediaCommand.STOP
            else -> return
        }
        dispatchCommand(command)
    }

    private fun createChannel() {
        val manager = appContext.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(
                config.channelId,
                config.channelName,
                config.channelImportance,
            ),
        )
    }

    private fun mediaButtonReceiverIntent(): PendingIntent =
        PendingIntent.getBroadcast(
            appContext,
            0,
            Intent(appContext, config.mediaReceiver).setAction(Intent.ACTION_MEDIA_BUTTON),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

    private fun postNotification(activeSession: MediaSession, player: MediaPlayer) {
        val builder = AndroidNotification.Builder(appContext, config.channelId)
            .setSmallIcon(config.smallIcon)
            .setContentTitle(player.metadata.title.ifBlank { player.name })
            .setContentText(player.metadata.artist)
            .setSubText(config.subText(player))
            .setVisibility(AndroidNotification.VISIBILITY_PUBLIC)
            .setOngoing(player.status == PlaybackStatus.PLAYING)
            .setStyle(
                AndroidNotification.MediaStyle()
                    .setMediaSession(activeSession.sessionToken)
                    .setShowActionsInCompactView(0, 1, 2),
            )
            .addAction(
                AndroidNotification.Action.Builder(
                    android.R.drawable.ic_media_previous,
                    "Previous",
                    actionIntent(MediaCommand.PREVIOUS, 1),
                ).build(),
            )
            .addAction(
                AndroidNotification.Action.Builder(
                    if (player.status == PlaybackStatus.PLAYING) {
                        android.R.drawable.ic_media_pause
                    } else {
                        android.R.drawable.ic_media_play
                    },
                    if (player.status == PlaybackStatus.PLAYING) "Pause" else "Play",
                    actionIntent(
                        if (player.status == PlaybackStatus.PLAYING) {
                            MediaCommand.PAUSE
                        } else {
                            MediaCommand.PLAY
                        },
                        2,
                    ),
                ).build(),
            )
            .addAction(
                AndroidNotification.Action.Builder(
                    android.R.drawable.ic_media_next,
                    "Next",
                    actionIntent(MediaCommand.NEXT, 3),
                ).build(),
            )
        config.contentIntent(player)?.let(builder::setContentIntent)
        runCatching {
            appContext.getSystemService(NotificationManager::class.java)
                .notify(config.notificationId, builder.build())
        }.onFailure { Log.w(TAG, "Could not post media notification", it) }
    }

    private fun cancelNotification() {
        runCatching {
            appContext.getSystemService(NotificationManager::class.java)
                .cancel(config.notificationId)
        }
    }

    private fun actionIntent(command: MediaCommand, requestCode: Int): PendingIntent =
        PendingIntent.getBroadcast(
            appContext,
            requestCode,
            Intent(appContext, config.mediaReceiver)
                .setAction(ACTION_REMOTE_COMMAND)
                .putExtra(EXTRA_COMMAND, command.name),
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

    private companion object {
        const val TAG = "AndroidRemoteMediaSession"
        const val ACTION_REMOTE_COMMAND = "io.github.vafu.mist.kmp.action.MEDIA_COMMAND"
        const val EXTRA_COMMAND = "command"
    }
}

private fun MediaPlayer.toPlatformMetadata(): PlatformMetadata =
    PlatformMetadata.Builder()
        .putString(PlatformMetadata.METADATA_KEY_TITLE, metadata.title.ifBlank { name })
        .putString(PlatformMetadata.METADATA_KEY_ARTIST, metadata.artist)
        .putString(PlatformMetadata.METADATA_KEY_ALBUM, metadata.album)
        .apply {
            metadata.durationMs?.let {
                putLong(PlatformMetadata.METADATA_KEY_DURATION, it.toLong())
            }
            artworkPath?.let { path ->
                runCatching { BitmapFactory.decodeFile(path) }
                    .getOrNull()
                    ?.let { bitmap ->
                        putBitmap(PlatformMetadata.METADATA_KEY_ALBUM_ART, bitmap)
                        putBitmap(PlatformMetadata.METADATA_KEY_ART, bitmap)
                    }
            }
        }
        .build()

private fun MediaPlayer.toPlaybackState(): PlaybackState {
    val actions = PlaybackState.ACTION_PLAY_PAUSE or
        PlaybackState.ACTION_STOP or
        PlaybackState.ACTION_PLAY or
        PlaybackState.ACTION_PAUSE or
        PlaybackState.ACTION_SKIP_TO_NEXT or
        PlaybackState.ACTION_SKIP_TO_PREVIOUS
    val state = when (status) {
        PlaybackStatus.PLAYING -> PlaybackState.STATE_PLAYING
        PlaybackStatus.PAUSED -> PlaybackState.STATE_PAUSED
        PlaybackStatus.STOPPED -> PlaybackState.STATE_STOPPED
    }
    return PlaybackState.Builder()
        .setActions(actions)
        .setState(state, positionMs?.toLong() ?: 0L, 1.0f)
        .build()
}
