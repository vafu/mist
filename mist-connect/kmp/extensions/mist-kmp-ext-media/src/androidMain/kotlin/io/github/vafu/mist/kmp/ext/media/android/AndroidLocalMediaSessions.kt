package io.github.vafu.mist.kmp.ext.media.android

import android.content.ComponentName
import android.content.Context
import android.graphics.Bitmap
import android.media.MediaDescription
import android.media.session.MediaController
import android.media.session.MediaSessionManager
import android.media.session.PlaybackState
import android.os.Handler
import android.os.Looper
import android.util.Log
import io.github.vafu.mist.ext.media.MediaArtwork
import io.github.vafu.mist.ext.media.MediaCapabilities
import io.github.vafu.mist.ext.media.MediaCommand
import io.github.vafu.mist.ext.media.MediaCommandHandler
import io.github.vafu.mist.ext.media.MediaMetadata
import io.github.vafu.mist.ext.media.MediaOrigin
import io.github.vafu.mist.ext.media.MediaPlayer
import io.github.vafu.mist.ext.media.PlaybackStatus
import io.github.vafu.mist.kmp.ext.media.MistMedia
import io.github.vafu.mist.sdk.DeviceInfo
import java.io.File
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Configuration for [AndroidLocalMediaSessions]. */
public data class AndroidMediaConfig(
    public val deviceInfo: DeviceInfo,
    public val artworkDirectory: File,
) {
    public companion object {
        public fun forContext(
            context: Context,
            deviceInfo: DeviceInfo,
        ): AndroidMediaConfig =
            AndroidMediaConfig(
                deviceInfo = deviceInfo,
                artworkDirectory = File(context.cacheDir, "mist/media-artwork"),
            )
    }
}

/**
 * Publishes Android's active media sessions as Mist local players and forwards
 * commands addressed to those players.
 */
public class AndroidLocalMediaSessions public constructor(
    context: Context,
    private val listenerComponent: ComponentName,
    private val config: AndroidMediaConfig = AndroidMediaConfig.forContext(context, defaultDeviceInfo()),
) {
    private val appContext: Context = context.applicationContext
    private val manager: MediaSessionManager? =
        appContext.getSystemService(MediaSessionManager::class.java)
    private val mainHandler: Handler = Handler(Looper.getMainLooper())
    private val callbacks: MutableMap<String, MediaController.Callback> = mutableMapOf()
    private var media: MistMedia? = null
    private var scope: CoroutineScope? = null
    private var currentPlayers: List<MediaPlayer> = emptyList()
    private var started: Boolean = false

    private val sessionListener =
        MediaSessionManager.OnActiveSessionsChangedListener { controllers ->
            publish(controllers)
        }

    /** Callback passed to `attachMedia` for commands addressed to local players. */
    public val commandHandler: MediaCommandHandler = object : MediaCommandHandler {
        override fun command(playerId: String, command: MediaCommand) {
            val activeScope = scope
            if (activeScope == null) {
                Log.w(TAG, "Local media command arrived before bridge start")
                return
            }
            activeScope.launch {
                runCatching { dispatchCommand(playerId, command) }
                    .onFailure { Log.w(TAG, "media command failed", it) }
            }
        }
    }

    /** Binds the Mist media handle used to publish local players. */
    public fun attach(media: MistMedia) {
        this.media = media
        publishLocal(currentPlayers)
    }

    /** Starts observing active Android media sessions. */
    public fun start(scope: CoroutineScope) {
        if (started) return
        started = true
        this.scope = scope
        val manager = manager ?: run {
            Log.e(TAG, "no MediaSessionManager")
            return
        }
        runCatching {
            manager.addOnActiveSessionsChangedListener(
                sessionListener,
                listenerComponent,
                mainHandler,
            )
        }
        runCatching { publish(manager.getActiveSessions(listenerComponent)) }
            .onFailure { Log.e(TAG, "getActiveSessions failed", it) }
    }

    /** Stops observing sessions and clears published local players. */
    public fun stop() {
        started = false
        runCatching { manager?.removeOnActiveSessionsChangedListener(sessionListener) }
        callbacks.clear()
        currentPlayers = emptyList()
        publishLocal(emptyList())
        scope = null
    }

    private fun publish(controllers: List<MediaController>?) {
        val active = controllers.orEmpty()
        val players = active
            .filter { it.packageName != appContext.packageName }
            .mapNotNull(::snapshot)
        currentPlayers = players
        publishLocal(players)
        registerCallbacks(active)
    }

    private fun publishLocal(players: List<MediaPlayer>) {
        val media = media ?: return
        runCatching { media.publishLocal(players) }
            .onFailure { Log.w(TAG, "Could not publish local media", it) }
    }

    private fun registerCallbacks(controllers: List<MediaController>) {
        val active = controllers.mapNotNull { it.sessionToken?.toString() }.toSet()
        callbacks.keys.retainAll(active)
        for (controller in controllers) {
            val token = controller.sessionToken?.toString() ?: continue
            if (callbacks.containsKey(token)) continue
            val callback = object : MediaController.Callback() {
                override fun onPlaybackStateChanged(state: PlaybackState?) = republish()
                override fun onMetadataChanged(metadata: android.media.MediaMetadata?) = republish()
                override fun onSessionDestroyed() = republish()
            }
            runCatching { controller.registerCallback(callback, mainHandler) }
            callbacks[token] = callback
        }
    }

    private fun republish() {
        val manager = manager ?: return
        runCatching { publish(manager.getActiveSessions(listenerComponent)) }
            .onFailure { Log.e(TAG, "getActiveSessions failed", it) }
    }

    private fun snapshot(controller: MediaController): MediaPlayer? {
        val playback = controller.playbackState ?: return null
        val metadata = controller.metadata
        val description: MediaDescription? = metadata?.description
        val actions = playback.actions
        val commands = buildList {
            if (actions and PlaybackState.ACTION_PLAY != 0L) add(MediaCommand.PLAY)
            if (actions and PlaybackState.ACTION_PAUSE != 0L) add(MediaCommand.PAUSE)
            if (actions and PlaybackState.ACTION_PLAY_PAUSE != 0L) add(MediaCommand.PLAY_PAUSE)
            if (actions and PlaybackState.ACTION_SKIP_TO_NEXT != 0L) add(MediaCommand.NEXT)
            if (actions and PlaybackState.ACTION_SKIP_TO_PREVIOUS != 0L) add(MediaCommand.PREVIOUS)
            if (actions and PlaybackState.ACTION_STOP != 0L) add(MediaCommand.STOP)
        }
        val artwork = artwork(metadata, controller)
        val id = controller.sessionToken?.toString() ?: controller.packageName
        return MediaPlayer(
            id = id,
            endpointId = "",
            name = controller.packageName,
            device = config.deviceInfo,
            origin = MediaOrigin.LOCAL,
            status = when (playback.state) {
                PlaybackState.STATE_PLAYING -> PlaybackStatus.PLAYING
                PlaybackState.STATE_PAUSED,
                PlaybackState.STATE_BUFFERING,
                -> PlaybackStatus.PAUSED
                else -> PlaybackStatus.STOPPED
            },
            metadata = MediaMetadata(
                title = description?.title?.toString()
                    ?: metadata?.getString(android.media.MediaMetadata.METADATA_KEY_TITLE)
                    ?: "",
                artist = description?.subtitle?.toString()
                    ?: metadata?.getString(android.media.MediaMetadata.METADATA_KEY_ARTIST)
                    ?: "",
                album = metadata?.getString(android.media.MediaMetadata.METADATA_KEY_ALBUM) ?: "",
                artUrl = "",
                artwork = artwork,
                durationMs = metadata
                    ?.getLong(android.media.MediaMetadata.METADATA_KEY_DURATION)
                    ?.takeIf { it > 0 }
                    ?.toULong(),
            ),
            artworkPath = artwork?.path,
            capabilities = MediaCapabilities(commands),
            positionMs = playback.position.takeIf { it >= 0 }?.toULong(),
        )
    }

    private fun artwork(
        metadata: android.media.MediaMetadata?,
        controller: MediaController,
    ): MediaArtwork? {
        val bitmap = metadata?.getBitmap(android.media.MediaMetadata.METADATA_KEY_ALBUM_ART)
            ?: metadata?.getBitmap(android.media.MediaMetadata.METADATA_KEY_ART)
            ?: metadata?.getBitmap(android.media.MediaMetadata.METADATA_KEY_DISPLAY_ICON)
            ?: return null
        val directory = config.artworkDirectory
        if (!directory.exists() && !directory.mkdirs()) return null
        val id = controller.sessionToken?.toString() ?: controller.packageName
        val target = File(directory, "art-${id.hashCode()}.png")
        val written = runCatching {
            target.outputStream().use { output ->
                bitmap.compress(Bitmap.CompressFormat.PNG, 100, output)
            }
        }.getOrDefault(false)
        if (!written) return null
        return MediaArtwork(mimeType = "image/png", path = target.absolutePath)
    }

    private suspend fun dispatchCommand(playerId: String, command: MediaCommand) {
        val controller = controllerFor(playerId) ?: return
        val transport = controller.transportControls
        withContext(Dispatchers.Main) {
            when (command) {
                MediaCommand.PLAY -> transport.play()
                MediaCommand.PAUSE -> transport.pause()
                MediaCommand.PLAY_PAUSE -> transport.play()
                MediaCommand.NEXT -> transport.skipToNext()
                MediaCommand.PREVIOUS -> transport.skipToPrevious()
                MediaCommand.STOP -> transport.stop()
            }
        }
    }

    private suspend fun controllerFor(playerId: String): MediaController? {
        val manager = manager ?: return null
        return withContext(Dispatchers.Main) {
            runCatching {
                manager.getActiveSessions(listenerComponent).firstOrNull {
                    (it.sessionToken?.toString() ?: it.packageName) == playerId
                }
            }.getOrNull()
        }
    }

    private companion object {
        const val TAG = "AndroidLocalMediaSessions"

        fun defaultDeviceInfo(): DeviceInfo =
            DeviceInfo(
                displayName = android.os.Build.MODEL,
                deviceClass = io.github.vafu.mist.sdk.DeviceClass.PHONE,
                platform = io.github.vafu.mist.sdk.Platform.ANDROID,
            )
    }
}
