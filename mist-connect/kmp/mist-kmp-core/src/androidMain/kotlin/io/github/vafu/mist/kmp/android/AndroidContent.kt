package io.github.vafu.mist.kmp.android

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import java.io.File
import java.io.IOException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

/**
 * Android content-URI helpers shared by Mist KMP extensions.
 *
 * These helpers are independent of the Mist runtime handle so applications can
 * import user-selected documents in either the UI process or the process that
 * owns the runtime.
 */
public object AndroidContent {
    /** Returns a sanitized display name for a content URI, or a fallback name. */
    public fun displayName(context: Context, uri: Uri): String {
        val queried = runCatching {
            context.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME),
                null,
                null,
                null,
            )?.use { cursor ->
                if (cursor.moveToFirst()) cursor.getString(0) else null
            }
        }.getOrNull()
        val candidate = queried?.takeIf { it.isNotBlank() }
            ?: uri.lastPathSegment.orEmpty()
        return sanitizeFileName(candidate)
    }

    /** Resolves the MIME type for [uri], falling back to `application/octet-stream`. */
    public fun mimeType(context: Context, uri: Uri): String =
        context.contentResolver.getType(uri) ?: "application/octet-stream"

    /** Produces a safe single path segment for a file name. */
    public fun sanitizeFileName(name: String, fallback: String = "file"): String {
        val cleaned = name
            .substringAfterLast('/')
            .substringAfterLast('\\')
            .replace(Regex("[\\u0000-\\u001f\\u007f]"), "_")
            .trim()
        return cleaned.takeIf { it.isNotBlank() && it != "." && it != ".." } ?: fallback
    }

    /**
     * Copies the content behind [uri] into a new unique file in [directory].
     *
     * Returns `null` when the URI cannot be read, the destination cannot be
     * written, or [maxBytes] would be exceeded. Partial files are removed on
     * failure.
     */
    public suspend fun copyUriToFile(
        context: Context,
        uri: Uri,
        directory: File,
        preferredName: String? = null,
        maxBytes: Long? = null,
    ): File? = withContext(Dispatchers.IO) {
        var target: File? = null
        try {
            if (!directory.exists() && !directory.mkdirs()) {
                return@withContext null
            }
            val name = sanitizeFileName(
                preferredName?.takeIf { it.isNotBlank() } ?: displayName(context, uri),
            )
            val file = uniqueFile(directory, name)
            target = file
            val input = context.contentResolver.openInputStream(uri)
                ?: return@withContext null
            input.use { source ->
                file.outputStream().use { output ->
                    val buffer = ByteArray(DEFAULT_BUFFER_SIZE)
                    var total = 0L
                    while (true) {
                        val read = source.read(buffer)
                        if (read < 0) break
                        total += read
                        if (maxBytes != null && total > maxBytes) {
                            throw IOException("Content exceeds $maxBytes bytes")
                        }
                        output.write(buffer, 0, read)
                    }
                }
            }
            file
        } catch (error: Exception) {
            target?.delete()
            null
        }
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
}
