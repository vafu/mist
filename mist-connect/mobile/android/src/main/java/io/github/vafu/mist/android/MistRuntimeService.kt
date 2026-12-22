package io.github.vafu.mist.android

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ComponentName
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.IBinder
import android.os.RemoteCallbackList
import android.util.Log
import io.github.vafu.mist.android.R
import io.github.vafu.mist.ext.clipboard.ClipboardContent
import io.github.vafu.mist.ext.clipboard.ReceivedClipboard
import io.github.vafu.mist.kmp.MistDevices
import io.github.vafu.mist.kmp.MistKmpOptions
import io.github.vafu.mist.kmp.MistKmpRuntime
import io.github.vafu.mist.kmp.MistPairing
import io.github.vafu.mist.kmp.android.AndroidContent
import io.github.vafu.mist.kmp.android.AndroidKeystoreSecretStore
import io.github.vafu.mist.kmp.createMistKmpRuntime
import io.github.vafu.mist.kmp.eventsFlow
import io.github.vafu.mist.kmp.ext.blobs.MistBlobs
import io.github.vafu.mist.kmp.ext.blobs.attachBlobs
import io.github.vafu.mist.kmp.ext.clipboard.MistClipboard
import io.github.vafu.mist.kmp.ext.clipboard.android.AndroidClipboard
import io.github.vafu.mist.kmp.ext.clipboard.android.AndroidClipboardConfig
import io.github.vafu.mist.kmp.ext.clipboard.attachClipboard
import io.github.vafu.mist.kmp.ext.files.MistFiles
import io.github.vafu.mist.kmp.ext.files.android.AndroidFiles
import io.github.vafu.mist.kmp.ext.files.android.AndroidFilesConfig
import io.github.vafu.mist.kmp.ext.files.attachFiles
import io.github.vafu.mist.kmp.ext.files.offersFlow
import io.github.vafu.mist.kmp.ext.media.MistMedia
import io.github.vafu.mist.kmp.ext.media.android.AndroidLocalMediaSessions
import io.github.vafu.mist.kmp.ext.media.android.AndroidMediaConfig
import io.github.vafu.mist.kmp.ext.media.android.AndroidMediaSessionConfig
import io.github.vafu.mist.kmp.ext.media.android.AndroidRemoteMediaSession
import io.github.vafu.mist.kmp.ext.media.attachMedia
import io.github.vafu.mist.kmp.ext.notifications.MistNotifications
import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationBridge
import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationChannels
import io.github.vafu.mist.kmp.ext.notifications.android.AndroidNotificationConfig
import io.github.vafu.mist.kmp.ext.notifications.attachNotifications
import io.github.vafu.mist.kmp.ext.vaults.MistVaultServices
import io.github.vafu.mist.kmp.ext.vaults.attachVaults
import io.github.vafu.mist.sdk.AppConfig
import io.github.vafu.mist.sdk.DeviceClass
import io.github.vafu.mist.sdk.DeviceInfo
import io.github.vafu.mist.sdk.DeviceStatus
import io.github.vafu.mist.sdk.PairingOffer
import io.github.vafu.mist.sdk.Platform
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.collect
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking

/** Owns the only Android Rust runtime, in the dedicated `:mist` process. */
public class MistRuntimeService : Service() {
    private val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val runtimeReady = CompletableDeferred<MistClipboard?>()
    private val callbacks: RemoteCallbackList<IMistCallback> = RemoteCallbackList()

    @Volatile
    private var currentSnapshot: Bundle = stateBundle()

    @Volatile
    private var managedDevices: List<io.github.vafu.mist.sdk.ManagedDevice> = emptyList()

    @Volatile
    private var foregroundStarted: Boolean = false
    private var app: MistKmpRuntime? = null
    private var blobs: MistBlobs? = null
    private var devices: MistDevices? = null
    private var pairing: MistPairing? = null
    private var notifications: MistNotifications? = null
    private var clipboard: MistClipboard? = null
    private var files: MistFiles? = null
    private var media: MistMedia? = null
    private var vaults: MistVaultServices? = null
    private var notificationBridge: AndroidNotificationBridge? = null
    private var localMedia: AndroidLocalMediaSessions? = null
    private var remoteMedia: AndroidRemoteMediaSession? = null

    private val binder: IMistService.Stub = object : IMistService.Stub() {
        override fun snapshot(): Bundle = Bundle(currentSnapshot)

        override fun registerCallback(callback: IMistCallback) {
            callbacks.register(callback)
            runCatching { callback.onStateChanged(Bundle(currentSnapshot)) }
        }

        override fun unregisterCallback(callback: IMistCallback) {
            callbacks.unregister(callback)
        }

        override fun initiatePairing(callback: IMistResultCallback) {
            runOperation(callback) {
                val service = requirePairing()
                val offer = service.initiate().encoded
                scope.launch {
                    runCatching { service.waitForPeer() }
                        .onFailure { Log.e(TAG, "Incoming pairing failed", it) }
                }
                Bundle().apply { putString(KEY_VALUE, offer) }
            }
        }

        override fun cancelPairing() {
            pairing?.cancel()
        }

        override fun acceptPairing(offer: String, callback: IMistResultCallback) {
            runOperation(callback) {
                requirePairing().accept(PairingOffer(offer))
                Bundle.EMPTY
            }
        }

        override fun selectDevice(
            endpointId: String,
            selected: Boolean,
            callback: IMistResultCallback,
        ) {
            runOperation(callback) {
                requireDevices().select(endpointId, selected)
                publishSnapshot()
                Bundle.EMPTY
            }
        }

        override fun connectDevice(endpointId: String, callback: IMistResultCallback) {
            runOperation(callback) {
                requireDevices().connect(endpointId)
                Bundle.EMPTY
            }
        }

        override fun disconnectDevice(endpointId: String, callback: IMistResultCallback) {
            runOperation(callback) {
                requireDevices().disconnect(endpointId)
                publishSnapshot()
                Bundle.EMPTY
            }
        }

        override fun forgetDevice(endpointId: String, callback: IMistResultCallback) {
            runOperation(callback) {
                requireDevices().forget(endpointId)
                publishSnapshot()
                Bundle.EMPTY
            }
        }

        override fun pushClipboard(
            content: Bundle,
            targets: Array<String>,
            callback: IMistResultCallback,
        ) {
            runOperation(callback) {
                requireClipboard().push(
                    content.toClipboardContent(),
                    targets.toList(),
                )
                Bundle.EMPTY
            }
        }

        override fun shareFile(
            path: String,
            targets: Array<String>,
            callback: IMistResultCallback,
        ) {
            runOperation(callback) {
                requireFiles().share(path, targets.toList())
                Bundle.EMPTY
            }
        }
    }

    override fun onCreate() {
        super.onCreate()
        createNotificationChannels()
        startForeground(FOREGROUND_NOTIFICATION_ID, foregroundNotification())
        foregroundStarted = true
        scope.launch { startRuntime() }
    }

    override fun onBind(intent: Intent?): IBinder = binder

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == MistServiceStarter.ACTION_STOP) {
            stopSelf()
            return START_NOT_STICKY
        }
        startForeground(FOREGROUND_NOTIFICATION_ID, foregroundNotification())
        foregroundStarted = true
        intent?.let(MistServiceStarter::sharePayload)?.let { payload ->
            val asFile = intent.let(MistServiceStarter::shareAsFile)
            scope.launch { sendShare(payload, asFile) }
        }
        return START_STICKY
    }

    /**
     * Sends share-sheet content once the runtime is ready.
     *
     * A share can cold-start this service, so readiness is awaited rather than
     * assumed; failures are logged instead of being silently dropped.
     */
    private suspend fun sendShare(payload: SharePayload, asFile: Boolean) {
        val clipboard = runtimeReady.await()
        if (clipboard == null) {
            Log.e(TAG, "Mist runtime failed to start; dropping share")
            return
        }
        if (asFile) {
            val uri = when (payload) {
                is SharePayload.Text -> {
                    Log.e(TAG, "Cannot send text as a file")
                    return
                }
                is SharePayload.Image -> payload.uri
                is SharePayload.File -> payload.uri
            }
            val file = importSharedFile(uri)
            if (file == null) {
                Log.e(TAG, "Could not read shared file")
                return
            }
            runCatching {
                val offered = requireFiles().share(file.absolutePath, emptyList())
                Log.i(TAG, "Offered ${offered.name} (${offered.size} bytes)")
            }.onFailure { Log.e(TAG, "Could not share file", it) }
            return
        }
        val content = when (payload) {
            is SharePayload.Text -> ClipboardContent.Text(payload.text)
            is SharePayload.Image -> {
                val file = importSharedFile(payload.uri)
                if (file == null) {
                    Log.e(TAG, "Could not read shared image")
                    return
                }
                ClipboardContent.Blob(payload.mimeType, file.absolutePath)
            }
            is SharePayload.File -> {
                Log.e(TAG, "Files must be shared through the file transfer target")
                return
            }
        }
        runCatching {
            clipboard.push(content, emptyList())
        }.onFailure { error ->
            Log.e(TAG, "Could not send shared content", error)
        }
    }

    private suspend fun importSharedFile(uri: android.net.Uri): File? =
        AndroidContent.copyUriToFile(
            context = this,
            uri = uri,
            directory = File(cacheDir, "files/out"),
            preferredName = AndroidContent.displayName(this, uri),
            maxBytes = null,
        )

    override fun onTaskRemoved(rootIntent: Intent?) {
        Log.i(TAG, "Mist task removed; keeping the runtime service alive")
    }

    override fun onDestroy() {
        callbacks.kill()
        MistProcessHolder.notificationBridge = null
        MistProcessHolder.remoteMediaSession = null
        runCatching { notificationBridge?.close() }
        notificationBridge = null
        runCatching { remoteMedia?.close() }
        remoteMedia = null
        localMedia?.stop()
        localMedia = null
        scope.cancel()
        val currentApp = app
        if (currentApp != null) {
            runBlocking(Dispatchers.Default) { runCatching { currentApp.shutdown() } }
        }
        closeRuntimeHandles()
        super.onDestroy()
    }

    private suspend fun startRuntime() {
        val stateDirectory = filesDir.resolve("mist").absolutePath
        val appConfig = AppConfig(
            appId = "io.github.vafu.mist",
            secretNamespace = "io.github.vafu.mist",
            stateDirectory = stateDirectory,
        )
        val deviceInfo = DeviceInfo(
            displayName = Build.MODEL,
            deviceClass = DeviceClass.PHONE,
            platform = Platform.ANDROID,
        )
        val secretStore = AndroidKeystoreSecretStore(applicationContext, appConfig.secretNamespace)
        runCatching {
            val runtime = createMistKmpRuntime(
                appConfig,
                deviceInfo,
                MistKmpOptions(
                    platformSecrets = false,
                    localOnly = false,
                ),
                secretStore,
            )
            val runtimeHandle = runtime
            val blobsHandle = attachBlobs(
                runtimeHandle,
                File(stateDirectory, "blobs").absolutePath,
            )
            val devicesHandle = runtimeHandle.deviceManager()
            val pairingHandle = runtimeHandle.pairing()
            val notificationsHandle = attachNotifications(
                runtimeHandle,
                blobsHandle,
                File(stateDirectory, "notifications").absolutePath,
            )
            val clipboardHandle = attachClipboard(
                runtimeHandle,
                blobsHandle,
                File(stateDirectory, "clipboard").absolutePath,
            )
            val filesHandle = attachFiles(runtimeHandle, blobsHandle, null)
            val localMediaHandle = AndroidLocalMediaSessions(
                this,
                ComponentName(this, MistNotificationListenerService::class.java),
                AndroidMediaConfig.forContext(this, deviceInfo),
            )
            val mediaHandle = attachMedia(
                runtimeHandle,
                blobsHandle,
                File(stateDirectory, "media").absolutePath,
                localMediaHandle.commandHandler,
            )
            localMediaHandle.attach(mediaHandle)
            val vaultsHandle = attachVaults(
                runtimeHandle,
                blobsHandle,
                File(stateDirectory, "docs").absolutePath,
            )
            val notificationBridgeHandle = AndroidNotificationBridge(
                this,
                notificationsHandle,
                AndroidNotificationConfig(
                    smallIcon = R.drawable.ic_stat_mist,
                    channels = AndroidNotificationChannels(
                        defaultId = REMOTE_CHANNEL_ID,
                        defaultName = "Notifications from Mist devices",
                        silentId = REMOTE_SILENT_CHANNEL_ID,
                        silentName = "Silent notifications from Mist devices",
                    ),
                    actionReceiver = MistNotificationActionReceiver::class.java,
                    contentIntent = { received ->
                        openMainActivityIntent(received.notification.id.hashCode())
                    },
                ),
            )
            val clipboardAdapterHandle = AndroidClipboard(
                this,
                AndroidClipboardConfig.forContext(this),
            )
            val androidFilesHandle = AndroidFiles(
                this,
                filesHandle,
                AndroidFilesConfig(downloadFolder = "mist"),
                onError = { Log.w(TAG, "File inbox stream stopped", it) },
            )
            val remoteMediaHandle = AndroidRemoteMediaSession(
                this,
                mediaHandle,
                AndroidMediaSessionConfig(
                    channelId = MEDIA_CHANNEL_ID,
                    channelName = "Mist media controls",
                    smallIcon = R.drawable.ic_stat_mist,
                    notificationId = MEDIA_NOTIFICATION_ID,
                    mediaReceiver = MistMediaButtonReceiver::class.java,
                    subText = { player -> "Mist · ${player.device.displayName}" },
                ),
            )
            RuntimeHandles(
                runtime = runtimeHandle,
                blobs = blobsHandle,
                devices = devicesHandle,
                pairing = pairingHandle,
                notifications = notificationsHandle,
                clipboard = clipboardHandle,
                files = filesHandle,
                media = mediaHandle,
                vaults = vaultsHandle,
                notificationBridge = notificationBridgeHandle,
                clipboardAdapter = clipboardAdapterHandle,
                androidFiles = androidFilesHandle,
                localMedia = localMediaHandle,
                remoteMedia = remoteMediaHandle,
            )
        }.onSuccess { handles ->
            app = handles.runtime
            blobs = handles.blobs
            devices = handles.devices
            pairing = handles.pairing
            notifications = handles.notifications
            clipboard = handles.clipboard
            files = handles.files
            media = handles.media
            vaults = handles.vaults
            notificationBridge = handles.notificationBridge
            localMedia = handles.localMedia
            remoteMedia = handles.remoteMedia
            MistProcessHolder.notificationBridge = handles.notificationBridge
            MistProcessHolder.remoteMediaSession = handles.remoteMedia
            runtimeReady.complete(handles.clipboard)
            publishSnapshot()
            handles.notificationBridge.start(scope)
            handles.clipboardAdapter.applyIncoming(
                handles.clipboard,
                scope,
                onReceived = { notifyClipboardCallbacks(it) },
                onError = { Log.w(TAG, "Clipboard apply failed", it) },
            )
            handles.androidFiles.startPublishingInbox(scope)
            handles.localMedia.start(scope)
            handles.remoteMedia.start(scope)
            scope.launch { forwardDeviceEvents() }
            scope.launch { acceptIncomingFiles() }
        }.onFailure { error ->
            Log.e(TAG, "Mist runtime failed to start", error)
            runtimeReady.complete(null)
            currentSnapshot = stateBundle(startupError = error.message ?: "Mist startup failed")
            notifyCallbacks()
        }
    }

    private suspend fun forwardDeviceEvents() {
        try {
            requireDevices().eventsFlow().collect { publishSnapshot() }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            Log.w(TAG, "Device event stream stopped", error)
        }
    }

    /** Accepts every offered file into the inbox; publishing happens after. */
    private suspend fun acceptIncomingFiles() {
        val transfer = requireFiles()
        try {
            transfer.offersFlow().collect { offer ->
                runCatching { transfer.accept(offer) }
                    .onFailure { Log.w(TAG, "Could not accept offered file ${offer.name}", it) }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            Log.w(TAG, "File offer stream stopped", error)
        }
    }

    private fun notifyClipboardCallbacks(received: ReceivedClipboard) {
        val count = callbacks.beginBroadcast()
        try {
            repeat(count) { index ->
                runCatching {
                    callbacks.getBroadcastItem(index).onClipboardReceived(received.toBundle())
                }
            }
        } finally {
            callbacks.finishBroadcast()
        }
    }

    private fun publishSnapshot() {
        val runtime = app ?: return
        val manager = devices ?: return
        val managed = manager.list()
        managedDevices = managed
        currentSnapshot = stateBundle(
            runtime.endpointId(),
            managed,
        )
        notifyCallbacks()
        refreshForegroundNotification()
    }

    @Synchronized
    private fun notifyCallbacks() {
        val count = callbacks.beginBroadcast()
        try {
            repeat(count) { index ->
                runCatching { callbacks.getBroadcastItem(index).onStateChanged(Bundle(currentSnapshot)) }
            }
        } finally {
            callbacks.finishBroadcast()
        }
    }

    private fun runOperation(
        callback: IMistResultCallback,
        operation: suspend () -> Bundle,
    ) {
        scope.launch {
            runCatching { operation() }
                .onSuccess { runCatching { callback.onSuccess(it) } }
                .onFailure { error ->
                    runCatching { callback.onFailure(error.message ?: "Mist operation failed") }
                }
        }
    }

    private fun requireDevices(): MistDevices =
        devices ?: error("Mist runtime is not ready")

    private fun requirePairing(): MistPairing = pairing ?: error("Mist runtime is not ready")

    private fun requireClipboard(): MistClipboard =
        clipboard ?: error("Mist runtime is not ready")

    private fun requireFiles(): MistFiles =
        files ?: error("Mist runtime is not ready")

    private fun createNotificationChannels() {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(
                SERVICE_CHANNEL_ID,
                "Mist background service",
                NotificationManager.IMPORTANCE_LOW,
            ),
        )
    }

    private fun foregroundNotification(): android.app.Notification {
        val devices = managedDevices
        val connected = devices.filter { it.status == DeviceStatus.CONNECTED }
        val connecting = devices.filter { it.status == DeviceStatus.CONNECTING }

        val title = when {
            connected.isNotEmpty() -> "Connected"
            connecting.isNotEmpty() -> "Connecting…"
            else -> "Not connected"
        }
        val destinations = (connected.ifEmpty { connecting })
            .joinToString(" · ") { it.device.displayName }

        val builder = android.app.Notification.Builder(this, SERVICE_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_mist)
            .setContentTitle(title)
            .setContentIntent(openMainActivityIntent(0))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setShowWhen(false)
        if (destinations.isNotEmpty()) {
            builder
                .setContentText(destinations)
                .setStyle(android.app.Notification.BigTextStyle().bigText(destinations))
        }
        return builder.build()
    }

    /** Opens the main activity from the ongoing or a received notification. */
    private fun openMainActivityIntent(requestCode: Int): PendingIntent {
        val intent = Intent(this, MainActivity::class.java).apply {
            action = Intent.ACTION_MAIN
            addCategory(Intent.CATEGORY_LAUNCHER)
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        return PendingIntent.getActivity(
            this,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    /**
     * Reposts the ongoing notification so it reflects the current device state.
     * Safe to call before the service is foreground: it is a no-op then.
     */
    private fun refreshForegroundNotification() {
        if (!foregroundStarted) return
        runCatching {
            getSystemService(NotificationManager::class.java)
                .notify(FOREGROUND_NOTIFICATION_ID, foregroundNotification())
        }.onFailure { Log.w(TAG, "Could not update the service notification", it) }
    }

    private fun closeRuntimeHandles() {
        vaults?.close()
        media?.close()
        clipboard?.close()
        files?.close()
        notifications?.close()
        pairing?.close()
        devices?.close()
        blobs?.close()
        app?.close()
        vaults = null
        media = null
        clipboard = null
        files = null
        notifications = null
        pairing = null
        devices = null
        blobs = null
        app = null
        localMedia = null
        remoteMedia = null
    }

    private data class RuntimeHandles(
        val runtime: MistKmpRuntime,
        val blobs: MistBlobs,
        val devices: MistDevices,
        val pairing: MistPairing,
        val notifications: MistNotifications,
        val clipboard: MistClipboard,
        val files: MistFiles,
        val media: MistMedia,
        val vaults: MistVaultServices,
        val notificationBridge: AndroidNotificationBridge,
        val clipboardAdapter: AndroidClipboard,
        val androidFiles: AndroidFiles,
        val localMedia: AndroidLocalMediaSessions,
        val remoteMedia: AndroidRemoteMediaSession,
    )

    private companion object {
        const val TAG: String = "MistRuntimeService"

        const val FOREGROUND_NOTIFICATION_ID: Int = 1
        const val SERVICE_CHANNEL_ID: String = "mist_service"
        const val REMOTE_CHANNEL_ID: String = "mist_remote_notifications"
        const val REMOTE_SILENT_CHANNEL_ID: String = "mist_remote_notifications_silent"
        const val MEDIA_CHANNEL_ID: String = "mist_media"
        const val MEDIA_NOTIFICATION_ID: Int = 2
    }
}

internal const val KEY_READY: String = "ready"
internal const val KEY_ENDPOINT_ID: String = "endpoint_id"
internal const val KEY_DEVICES: String = "devices"
internal const val KEY_STARTUP_ERROR: String = "startup_error"
internal const val KEY_VALUE: String = "value"
internal const val KEY_CLIPBOARD_KIND: String = "clipboard_kind"
internal const val KEY_CLIPBOARD_TEXT: String = "clipboard_text"
internal const val KEY_CLIPBOARD_MIME_TYPE: String = "clipboard_mime_type"
internal const val KEY_CLIPBOARD_PATH: String = "clipboard_path"
internal const val KEY_CLIPBOARD_CONTENT: String = "clipboard_content"
internal const val KEY_CLIPBOARD_SOURCE_ENDPOINT_ID: String = "clipboard_source_endpoint_id"
internal const val KEY_CLIPBOARD_SOURCE_DEVICE: String = "clipboard_source_device"
internal const val KEY_CLIPBOARD_SHA256: String = "clipboard_sha256"

private fun stateBundle(
    endpointId: String = "",
    devices: List<io.github.vafu.mist.sdk.ManagedDevice> = emptyList(),
    startupError: String? = null,
): Bundle = Bundle().apply {
    putBoolean(KEY_READY, endpointId.isNotEmpty())
    putString(KEY_ENDPOINT_ID, endpointId)
    putString(KEY_STARTUP_ERROR, startupError)
    putParcelableArrayList(
        KEY_DEVICES,
        ArrayList(devices.map { device ->
            Bundle().apply {
                putString("endpoint_id", device.endpointId)
                putString("display_name", device.device.displayName)
                putString("device_class", device.device.deviceClass.name)
                putString("platform", device.device.platform.name)
                putString("status", device.status.name)
                putString("transport", device.transport.name)
                putBoolean("selected", device.selected)
            }
        }),
    )
}

internal fun ClipboardContent.toBundle(): Bundle = Bundle().apply {
    when (this@toBundle) {
        is ClipboardContent.Text -> {
            putString(KEY_CLIPBOARD_KIND, "text")
            putString(KEY_CLIPBOARD_TEXT, text)
        }
        is ClipboardContent.Blob -> {
            putString(KEY_CLIPBOARD_KIND, "blob")
            putString(KEY_CLIPBOARD_MIME_TYPE, mimeType)
            putString(KEY_CLIPBOARD_PATH, path)
        }
    }
}

internal fun Bundle.toClipboardContent(): ClipboardContent =
    when (getString(KEY_CLIPBOARD_KIND)) {
        "text" -> ClipboardContent.Text(getString(KEY_CLIPBOARD_TEXT).orEmpty())
        "blob" -> ClipboardContent.Blob(
            getString(KEY_CLIPBOARD_MIME_TYPE).orEmpty(),
            getString(KEY_CLIPBOARD_PATH).orEmpty(),
        )
        else -> error("unknown clipboard content")
    }

internal fun ReceivedClipboard.toBundle(): Bundle = Bundle().apply {
    putString(KEY_CLIPBOARD_SOURCE_ENDPOINT_ID, sourceEndpointId)
    putString(KEY_CLIPBOARD_SOURCE_DEVICE, sourceDevice.displayName)
    putString(KEY_CLIPBOARD_SHA256, sha256)
    putBundle(KEY_CLIPBOARD_CONTENT, content.toBundle())
}
