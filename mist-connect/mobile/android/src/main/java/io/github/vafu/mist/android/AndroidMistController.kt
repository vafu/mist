package io.github.vafu.mist.android

import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.net.Uri
import android.os.Bundle
import android.os.IBinder
import io.github.vafu.mist.MistController
import io.github.vafu.mist.MistControllerState
import io.github.vafu.mist.ext.clipboard.ClipboardContent
import io.github.vafu.mist.kmp.android.AndroidContent
import io.github.vafu.mist.kmp.ext.clipboard.android.AndroidClipboard
import io.github.vafu.mist.kmp.ext.clipboard.android.AndroidClipboardConfig
import io.github.vafu.mist.sdk.ConnectionTransport
import io.github.vafu.mist.sdk.DeviceClass
import io.github.vafu.mist.sdk.DeviceInfo
import io.github.vafu.mist.sdk.DeviceStatus
import io.github.vafu.mist.sdk.ManagedDevice
import io.github.vafu.mist.sdk.Platform
import java.io.File
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Binder-backed Android implementation of the shared mobile controller. */
public class AndroidMistController(context: Context) : MistController {
    private val applicationContext: Context = context.applicationContext
    private val remoteService = MutableStateFlow<IMistService?>(null)
    private val mutableState = MutableStateFlow(MistControllerState())

    override val state: StateFlow<MistControllerState> = mutableState.asStateFlow()

    private val clipboardReceivers = java.util.concurrent.CopyOnWriteArrayList<(Bundle) -> Unit>()
    private val clipboardAdapter =
        AndroidClipboard(applicationContext, AndroidClipboardConfig.forContext(applicationContext))

    private val callback: IMistCallback = object : IMistCallback.Stub() {
        override fun onStateChanged(state: Bundle) {
            mutableState.value = state.toControllerState()
        }

        override fun onClipboardReceived(content: Bundle) {
            clipboardReceivers.forEach { receiver -> runCatching { receiver(content) } }
        }
    }

    private val connection: ServiceConnection = object : ServiceConnection {
        override fun onServiceConnected(name: ComponentName, binder: IBinder) {
            val remote = IMistService.Stub.asInterface(binder)
            remoteService.value = remote
            runCatching {
                remote.registerCallback(callback)
                mutableState.value = remote.snapshot().toControllerState()
            }.onFailure { error ->
                mutableState.value = MistControllerState(startupError = error.message)
            }
        }

        override fun onServiceDisconnected(name: ComponentName) {
            remoteService.value = null
            mutableState.value = mutableState.value.copy(
                ready = false,
                startupError = "Mist background service disconnected",
            )
        }
    }

    init {
        check(applicationContext.bindService(connectionIntent(), connection, Context.BIND_AUTO_CREATE)) {
            "Could not bind the Mist background service"
        }
    }

    override suspend fun initiatePairing(): String =
        request { remote, callback -> remote.initiatePairing(callback) }.getString(KEY_VALUE).orEmpty()

    override fun cancelPairing() {
        runCatching { remoteService.value?.cancelPairing() }
    }

    override suspend fun acceptPairing(offer: String) {
        request { remote, callback -> remote.acceptPairing(offer, callback) }
    }

    override suspend fun selectDevice(endpointId: String, selected: Boolean) {
        request { remote, callback -> remote.selectDevice(endpointId, selected, callback) }
    }

    override suspend fun connectDevice(endpointId: String) {
        request { remote, callback -> remote.connectDevice(endpointId, callback) }
    }

    override suspend fun disconnectDevice(endpointId: String) {
        request { remote, callback -> remote.disconnectDevice(endpointId, callback) }
    }

    override suspend fun forgetDevice(endpointId: String) {
        request { remote, callback -> remote.forgetDevice(endpointId, callback) }
    }

    override suspend fun sendClipboard(targets: List<String>) {
        val content = readClipboard() ?: return
        pushClipboard(content, targets)
    }

    private suspend fun pushClipboard(content: ClipboardContent, targets: List<String>) {
        request { remote, callback ->
            remote.pushClipboard(content.toBundle(), targets.toTypedArray(), callback)
        }
    }

    override suspend fun shareFile(path: String, targets: List<String>) {
        request { remote, callback ->
            remote.shareFile(path, targets.toTypedArray(), callback)
        }
    }

    /** Copies a picked document into app-private cache before sharing it. */
    public suspend fun cacheSharedFile(uri: Uri, displayName: String?): String? =
        AndroidContent.copyUriToFile(
            context = applicationContext,
            uri = uri,
            directory = File(applicationContext.cacheDir, "files/out"),
            preferredName = displayName,
        )?.absolutePath

    override fun subscribeClipboard(onReceived: (ClipboardContent) -> Unit): AutoCloseable {
        val receiver: (Bundle) -> Unit = { bundle ->
            val content = bundle.getBundle(KEY_CLIPBOARD_CONTENT)?.toClipboardContent()
            if (content != null) onReceived(content)
        }
        clipboardReceivers.add(receiver)
        return AutoCloseable { clipboardReceivers.remove(receiver) }
    }

    private suspend fun readClipboard(): ClipboardContent? = clipboardAdapter.readPrimaryClip()

    override fun close() {
        runCatching { remoteService.value?.unregisterCallback(callback) }
        runCatching { applicationContext.unbindService(connection) }
    }

    private fun connectionIntent(): Intent =
        Intent(applicationContext, MistRuntimeService::class.java).setAction(MistServiceStarter.ACTION_START)

    private suspend fun request(
        send: (IMistService, IMistResultCallback) -> Unit,
    ): Bundle {
        val remote = remoteService.filterNotNull().first()
        return suspendCancellableCoroutine { continuation ->
            val result = object : IMistResultCallback.Stub() {
                override fun onSuccess(result: Bundle) {
                    if (continuation.isActive) continuation.resume(result)
                }

                override fun onFailure(message: String) {
                    if (continuation.isActive) {
                        continuation.resumeWithException(IllegalStateException(message))
                    }
                }
            }
            runCatching { send(remote, result) }
                .onFailure { error ->
                    if (continuation.isActive) continuation.resumeWithException(error)
                }
        }
    }
}

private fun Bundle.toControllerState(): MistControllerState {
    @Suppress("DEPRECATION")
    val deviceBundles = getParcelableArrayList<Bundle>(KEY_DEVICES).orEmpty()
    return MistControllerState(
        endpointId = getString(KEY_ENDPOINT_ID).orEmpty(),
        devices = deviceBundles.map(Bundle::toManagedDevice),
        ready = getBoolean(KEY_READY),
        startupError = getString(KEY_STARTUP_ERROR),
    )
}

private fun Bundle.toManagedDevice(): ManagedDevice = ManagedDevice(
    endpointId = getString("endpoint_id").orEmpty(),
    device = DeviceInfo(
        displayName = getString("display_name").orEmpty(),
        deviceClass = DeviceClass.valueOf(getString("device_class").orEmpty()),
        platform = Platform.valueOf(getString("platform").orEmpty()),
    ),
    status = DeviceStatus.valueOf(getString("status").orEmpty()),
    transport = ConnectionTransport.valueOf(getString("transport").orEmpty()),
    selected = getBoolean("selected"),
)
