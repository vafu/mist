package io.github.vafu.mist.kmp.ext.media

import io.github.vafu.mist.ext.media.MediaEvent
import io.github.vafu.mist.ext.media.MediaException
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow

/** Collects media player updates until the stream closes. */
public fun MistMedia.eventsFlow(): Flow<MediaEvent> = flow {
    val stream = subscribe()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: MediaException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}
