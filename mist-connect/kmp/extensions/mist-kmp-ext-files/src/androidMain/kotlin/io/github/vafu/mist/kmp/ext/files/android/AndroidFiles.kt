package io.github.vafu.mist.kmp.ext.files.android

import android.content.ContentValues
import android.content.Context
import android.os.Build
import android.provider.MediaStore
import android.util.Log
import io.github.vafu.mist.ext.files.ReceivedFile
import io.github.vafu.mist.kmp.ext.files.MistFiles
import io.github.vafu.mist.kmp.ext.files.inboxFlow
import java.io.File
import java.io.IOException
import java.net.URLConnection
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch

/** Configuration for publishing received files into Android public storage. */
public data class AndroidFilesConfig(
    public val downloadFolder: String = "Mist",
    public val publishToDownloads: Boolean = true,
)

/** Publishes accepted file inbox entries into Android's Downloads collection. */
public class AndroidFiles public constructor(
    context: Context,
    private val files: MistFiles,
    private val config: AndroidFilesConfig = AndroidFilesConfig(),
    private val onError: (Throwable) -> Unit = {},
) {
    private val appContext: Context = context.applicationContext

    /**
     * Publishes one received inbox file into `Download/<downloadFolder>` and
     * removes the inbox copy on success. Returns false below Android 10 or when
     * publishing is disabled/fails.
     */
    public fun publishReceived(received: ReceivedFile): Boolean {
        if (!config.publishToDownloads || Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return false
        }
        val source = File(received.path)
        if (!source.isFile) {
            Log.e(TAG, "Received file is missing: ${received.path}")
            return false
        }
        val folder = config.downloadFolder.trim('/').ifBlank { "Download" }
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, received.name)
            put(
                MediaStore.Downloads.MIME_TYPE,
                URLConnection.guessContentTypeFromName(received.name)
                    ?: "application/octet-stream",
            )
            put(MediaStore.Downloads.RELATIVE_PATH, "Download/$folder")
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = runCatching {
            appContext.contentResolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, values)
        }.getOrNull() ?: return false
        return runCatching {
            val output = appContext.contentResolver.openOutputStream(uri)
                ?: throw IOException("could not open the Downloads entry")
            output.use { stream ->
                source.inputStream().use { input -> input.copyTo(stream) }
            }
            values.clear()
            values.put(MediaStore.Downloads.IS_PENDING, 0)
            appContext.contentResolver.update(uri, values, null, null)
            if (!source.delete()) {
                Log.w(TAG, "Published file but could not remove inbox copy: ${source.path}")
            }
            true
        }.getOrElse { error ->
            runCatching { appContext.contentResolver.delete(uri, null, null) }
            Log.e(TAG, "Could not publish received file", error)
            false
        }
    }

    /** Collects accepted inbox files and publishes each one until cancelled. */
    public fun startPublishingInbox(scope: CoroutineScope): Job = scope.launch {
        if (!config.publishToDownloads || Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return@launch
        }
        try {
            files.inboxFlow().collect { received ->
                if (!publishReceived(received)) {
                    Log.w(TAG, "Did not publish received file ${received.name}")
                }
            }
        } catch (error: CancellationException) {
            throw error
        } catch (error: Throwable) {
            onError(error)
        }
    }

    private companion object {
        const val TAG = "MistFiles"
    }
}
