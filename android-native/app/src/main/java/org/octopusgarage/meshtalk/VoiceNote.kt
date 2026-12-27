package org.octopusgarage.meshtalk

import java.nio.ByteBuffer
import uniffi.mesh_talk_mobile.FileCard

internal const val VOICE_LIMIT = 2 * 1024 * 1024
internal const val VOICE_DURATION = 60_000
internal const val CAPTION_LIMIT = 1024
private const val ALIGN = 256
private val filePattern = Regex("""voice-note-([1-9][0-9]?)s\.(m4a|webm|ogg)""")

internal fun FileCard.voiceSeconds(): Int? {
    if (!media || !encrypted || size !in 1uL..VOICE_LIMIT.toULong()) return null
    val match = filePattern.matchEntire(name) ?: return null
    val extension = match.groupValues[2]
    val expected = if (extension == "m4a") "audio/mp4" else "audio/$extension"
    return match.groupValues[1].toInt().takeIf { it <= 60 && mime == expected }
}

private fun validPrefix(bytes: ByteArray, mime: String): Boolean {
    if (bytes.size !in 8..VOICE_LIMIT) return false
    val view = ByteBuffer.wrap(bytes)
    return when (mime) {
        "audio/mp4" -> view.getInt(4) == 0x66747970 // ftyp
        "audio/webm" -> view.getInt(0) == 0x1a45dfa3
        "audio/ogg" -> view.getInt(0) == 0x4f676753 // OggS
        else -> false
    }
}

internal class VoiceClip private constructor(
    val audio: ByteArray, val name: String, val mime: String, val seconds: Int,
) {
    init { require(validPrefix(audio, mime)) }

    companion object {
        fun recorded(bytes: ByteArray, durationMs: Long): VoiceClip {
            val seconds = ((durationMs.coerceIn(0, VOICE_DURATION.toLong()) + 500) / 1000)
                .toInt().coerceAtLeast(1)
            return VoiceClip(bytes, "voice-note-${seconds}s.m4a", "audio/mp4", seconds)
        }

        fun received(card: FileCard, bytes: ByteArray): VoiceClip {
            require(bytes.size.toULong() == card.size)
            return VoiceClip(bytes, card.name, card.mime, requireNotNull(card.voiceSeconds()))
        }
    }

    // Android records AAC in MP4. Match the desktop trailing uuid box.
    // Only an explicit edit in the take's own field can contribute text.
    fun withCaption(value: String): ByteArray {
        if (value.isBlank()) return audio
        require(mime == "audio/mp4" && value.length <= CAPTION_LIMIT && '\u0000' !in value)
        val text = value.trim().encodeToByteArray(throwOnInvalidSequence = true)
        val total = (audio.size + 8 + tag.size + text.size + 4 + ALIGN - 1) / ALIGN * ALIGN
        require(total <= VOICE_LIMIT)
        val box = total - audio.size
        val output = audio.copyOf(total)
        ByteBuffer.wrap(output).apply {
            position(audio.size)
            putInt(box)
            putInt(0x75756964)
            put(tag)
            put(text)
            putShort(total - 4, text.size.toShort())
            putShort(total - 2, box.toShort())
        }
        return output
    }
}

// Same portable marker as frontend/src/lib/voiceCaption.ts.
private val tag = byteArrayOf(
    0x54, 0x70, 0xd1.toByte(), 0x13, 0xea.toByte(), 0x03, 0x4a, 0x14,
    0xa8.toByte(), 0x7c, 0x70, 0x81.toByte(), 0xdf.toByte(), 0x47, 0x44, 0x01,
)

internal fun voiceCaption(bytes: ByteArray, mime: String): String? {
    val size = bytes.size
    if (size % ALIGN != 0 || !validPrefix(bytes, mime)) return null
    val header = when (mime) {
        "audio/mp4" -> 8
        "audio/webm" -> 3
        else -> return null
    }
    val view = ByteBuffer.wrap(bytes)
    val length = view.getShort(size - 4).toInt() and 0xffff
    val box = view.getShort(size - 2).toInt() and 0xffff
    val start = size - box
    val pad = box - header - tag.size - length - 4
    if (start < 8 || length !in 1..(CAPTION_LIMIT * 3) || pad !in 0 until ALIGN) return null
    if (header == 8) {
        if (view.getInt(start) != box || view.getInt(start + 4) != 0x75756964) return null
    } else if (bytes[start] != 0xec.toByte() || view.getShort(start + 1).toInt() != (0x4000 or (box - 3))) {
        return null
    }
    if (tag.indices.any { bytes[start + header + it] != tag[it] }) return null
    val offset = start + header + tag.size
    if ((offset + length until size - 4).any { bytes[it] != 0.toByte() }) return null
    val text = try {
        bytes.decodeToString(offset, offset + length, throwOnInvalidSequence = true)
    } catch (_: java.nio.charset.CharacterCodingException) {
        return null
    }
    return text.takeIf { it.length <= CAPTION_LIMIT && '\u0000' !in it }?.trim()?.ifEmpty { null }
}
