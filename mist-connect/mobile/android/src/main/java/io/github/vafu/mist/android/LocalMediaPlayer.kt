package io.github.vafu.mist.android

import io.github.vafu.mist.ext.media.MediaCapabilities
import io.github.vafu.mist.ext.media.MediaMetadata
import io.github.vafu.mist.ext.media.PlaybackStatus

/** Platform player snapshot passed to the Rust runtime. */
internal data class LocalMediaPlayer(
    val id: String,
    val name: String,
    val status: PlaybackStatus,
    val metadata: MediaMetadata,
    val capabilities: MediaCapabilities,
    val positionMs: ULong?,
    val token: String,
)
