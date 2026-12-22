package io.github.vafu.mist.kmp.ext.clipboard

import io.github.vafu.mist.ext.clipboard.ClipboardException
import io.github.vafu.mist.ext.clipboard.ReceivedClipboard
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow

/** Collects received clipboard content until the stream closes. */
public fun MistClipboard.receivedFlow(): Flow<ReceivedClipboard> = flow {
    val stream = subscribe()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: ClipboardException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}
