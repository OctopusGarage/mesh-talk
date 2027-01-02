package org.octopusgarage.meshtalk

import uniffi.mesh_talk_mobile.FileCard

// Captured and ordinary attachment videos share the same verified reader.
// A file name alone never selects a decoder.
internal fun FileCard.previewableVideo(): Boolean {
    if (sticker != null || size == 0uL || size > MAX_ATTACHMENT_BYTES.toULong()) return false
    return when (name.substringAfterLast('.', "").lowercase()) {
        "mp4" -> mime == "video/mp4"
        "m4v" -> mime == "video/x-m4v"
        "mov" -> mime == "video/quicktime"
        "webm" -> mime == "video/webm"
        "ogv" -> mime == "video/ogg"
        else -> false
    }
}

internal fun FileCard.matchesVideo(header: ByteArray): Boolean {
    if (!previewableVideo()) return false
    val atom = if (header.size >= 8) header.decodeToString(4, 8) else null
    return when (mime) {
        "video/mp4", "video/x-m4v" -> atom == "ftyp"
        "video/quicktime" -> atom in listOf("ftyp", "moov", "mdat", "wide", "free")
        "video/webm" -> header.size >= 4 && header[0] == 26.toByte() && header[1] == 69.toByte() &&
            header[2] == (-33).toByte() && header[3] == (-93).toByte()
        "video/ogg" -> header.size >= 4 && header.decodeToString(0, 4) == "OggS"
        else -> false
    }
}

internal fun videoReadSize(at: Long, length: Long, capacity: Int, offset: Int, count: Int): Int {
    require(at >= 0 && offset in 0..capacity && count in 0..(capacity - offset))
    if (count == 0) return 0
    if (at >= length) return -1
    return minOf(count.toLong(), length - at, ATTACHMENT_CHUNK.toLong()).toInt()
}
