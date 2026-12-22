package io.github.vafu.mist.kmp.ext.clipboard.android

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import androidx.core.content.FileProvider
import io.github.vafu.mist.ext.clipboard.ClipboardContent
import io.github.vafu.mist.ext.clipboard.ReceivedClipboard
import io.github.vafu.mist.kmp.android.AndroidContent
import io.github.vafu.mist.kmp.ext.clipboard.MistClipboard
import io.github.vafu.mist.kmp.ext.clipboard.receivedFlow
import java.io.File
import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** Configuration for [AndroidClipboard]. */
public data class AndroidClipboardConfig(
    public val fileProviderAuthority: String,
    public val storageDirectory: File,
) {
    public companion object {
        public fun forContext(context: Context): AndroidClipboardConfig =
            AndroidClipboardConfig(
                fileProviderAuthority = "${context.packageName}.mist.clipboard",
                storageDirectory = File(context.filesDir, "mist/clipboard"),
            )
    }
}

/** Android clipboard read/apply adapter independent of the Mist runtime handle. */
public class AndroidClipboard public constructor(
    context: Context,
    private val config: AndroidClipboardConfig = AndroidClipboardConfig.forContext(context),
) {
    private val appContext: Context = context.applicationContext

    /** Reads the current primary clip as text or an image blob file. */
    public suspend fun readPrimaryClip(): ClipboardContent? = withContext(Dispatchers.Main) {
        val manager = appContext.getSystemService(ClipboardManager::class.java)
        val clip = manager.primaryClip ?: return@withContext null
        if (clip.itemCount == 0) return@withContext null
        val item = clip.getItemAt(0)
        val uri = item.uri
        if (uri != null) {
            val mimeType = appContext.contentResolver.getType(uri)
                ?: "application/octet-stream"
            if (mimeType.startsWith("image/")) {
                val file = AndroidContent.copyUriToFile(
                    context = appContext,
                    uri = uri,
                    directory = File(appContext.cacheDir, "mist/clipboard/out"),
                    preferredName = null,
                    maxBytes = MAX_CLIPBOARD_BLOB_BYTES,
                ) ?: return@withContext null
                return@withContext ClipboardContent.Blob(mimeType, file.absolutePath)
            }
        }
        item.coerceToText(appContext).toString().takeIf { it.isNotBlank() }?.let {
            ClipboardContent.Text(it)
        }
    }

    /** Applies clipboard content to the Android system clipboard. */
    public suspend fun apply(content: ClipboardContent) {
        when (content) {
            is ClipboardContent.Text -> withContext(Dispatchers.Main) {
                val manager = appContext.getSystemService(ClipboardManager::class.java)
                manager.setPrimaryClip(ClipData.newPlainText("Mist", content.text))
            }
            is ClipboardContent.Blob -> {
                val target = withContext(Dispatchers.IO) {
                    val source = File(content.path)
                    if (!source.isFile) {
                        throw IOException("Received clipboard blob is missing: ${content.path}")
                    }
                    val directory = config.storageDirectory
                    if (!directory.exists() && !directory.mkdirs()) {
                        throw IOException("Could not create clipboard storage directory")
                    }
                    val extension = extensionFor(content.mimeType)
                    val file = uniqueFile(
                        directory,
                        "clipboard-${System.currentTimeMillis()}.$extension",
                    )
                    source.copyTo(file, overwrite = false)
                    file
                }
                withContext(Dispatchers.Main) {
                    val uri = FileProvider.getUriForFile(
                        appContext,
                        config.fileProviderAuthority,
                        target,
                    )
                    val manager = appContext.getSystemService(ClipboardManager::class.java)
                    manager.setPrimaryClip(
                        ClipData.newUri(appContext.contentResolver, "Mist", uri),
                    )
                }
            }
        }
    }

    /**
     * Applies incoming clipboard content from [clipboard] until the collector
     * is cancelled or the stream closes.
     */
    public fun applyIncoming(
        clipboard: MistClipboard,
        scope: CoroutineScope,
        onReceived: ((ReceivedClipboard) -> Unit)? = null,
        onError: (Throwable) -> Unit = {},
    ): Job = scope.launch {
        try {
            clipboard.receivedFlow().collect { received ->
                apply(received.content)
                onReceived?.invoke(received)
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Throwable) {
            onError(error)
        }
    }

    private fun extensionFor(mimeType: String): String =
        when (mimeType) {
            "image/png" -> "png"
            "image/jpeg" -> "jpg"
            "image/webp" -> "webp"
            "image/gif" -> "gif"
            else -> "bin"
        }

    private fun uniqueFile(directory: File, name: String): File {
        val initial = File(directory, name)
        if (!initial.exists()) return initial
        val dot = name.lastIndexOf('.')
        val base = if (dot > 0) name.substring(0, dot) else name
        val extension = if (dot > 0) name.substring(dot) else ""
        var index = 1
        while (true) {
            val candidate = File(directory, "$base-$index$extension")
            if (!candidate.exists()) return candidate
            index += 1
        }
    }

    private companion object {
        const val MAX_CLIPBOARD_BLOB_BYTES = 32L * 1024L * 1024L
    }
}
