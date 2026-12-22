package io.github.vafu.mist.kmp.ext.files

import io.github.vafu.mist.ext.files.FileOffer
import io.github.vafu.mist.ext.files.ReceivedFile
import io.github.vafu.mist.ext.files.TransferException
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow

/** Collects incoming file offers until the stream closes. */
public fun MistFiles.offersFlow(): Flow<FileOffer> = flow {
    val stream = subscribe()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: TransferException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}

/** Collects files accepted into the inbox until the stream closes. */
public fun MistFiles.inboxFlow(): Flow<ReceivedFile> = flow {
    val stream = subscribeInbox()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: TransferException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}
