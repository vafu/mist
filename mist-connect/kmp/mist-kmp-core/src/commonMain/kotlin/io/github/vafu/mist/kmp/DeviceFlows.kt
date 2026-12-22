package io.github.vafu.mist.kmp

import io.github.vafu.mist.sdk.DeviceEvent
import io.github.vafu.mist.sdk.DeviceEventException
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.flow

/** Collects device-manager updates until the stream closes. */
public fun MistDevices.eventsFlow(): Flow<DeviceEvent> = flow {
    val stream = subscribe()
    try {
        while (true) {
            val event = try {
                stream.next()
            } catch (_: DeviceEventException.Closed) {
                return@flow
            }
            emit(event)
        }
    } finally {
        stream.close()
    }
}
