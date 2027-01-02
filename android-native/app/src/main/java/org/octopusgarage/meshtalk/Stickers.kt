package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.size
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.security.MessageDigest
import java.util.Base64
import uniffi.mesh_talk_mobile.StickerCard

internal const val MAX_STICKER_BYTES = 3L * 1024 * 1024

// Leave room for a full content ID and fallback in the v2 wire filename.
// Reject invalid edits instead of truncating a surrogate or grapheme.
internal fun validStickerLabel(label: String): Boolean {
    if (label.length > 80) return false
    val bytes = label.toByteArray()
    return bytes.size <= 80 && bytes.decodeToString() == label && label.none {
        it.isISOControl() || it == '\u061c' || it == '\u200e' || it == '\u200f' || it == '\ufeff' ||
            it in '\u202a'..'\u202e' || it in '\u2066'..'\u2069'
    }
}

// This ID describes artwork, never proof of delivery or authorization.
// Core checks the entire image and every animation frame before admission.
internal fun stickerName(bytes: ByteArray, mime: String?, label: String): String {
    require(bytes.size.toLong() in 1..MAX_STICKER_BYTES && validStickerLabel(label))
    val extension = when (mime) {
        "image/png" -> "png"
        "image/jpeg" -> "jpg"
        "image/gif" -> "gif"
        "image/webp" -> "webp"
        else -> throw IllegalArgumentException()
    }
    val hash = MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") {
        (it.toInt() and 255).toString(16).padStart(2, '0')
    }
    val clean = label.trim().split(Regex("\\s+")).joinToString(" ")
    val meta = "image:$hash\n🖼️" + if (clean.isEmpty()) "" else "\n$clean"
    val encoded = Base64.getUrlEncoder().withoutPadding().encodeToString(meta.toByteArray())
    val version = if (clean.isEmpty()) 1 else 2
    return "mt-sticker-v$version-$encoded.$extension"
}

internal fun stickerMime(bytes: ByteArray): String? {
    val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
    return options.outMimeType
}

@Composable
internal fun StickerCard.summary() = "[" + (label ?: stringResource(R.string.sticker)) + "]"

@Composable
internal fun ChatSticker(card: StickerCard, id: String, preview: suspend () -> Bitmap?) {
    val summary = card.summary()
    key(id, card) {
        val artwork by produceState<Bitmap?>(null) { value = preview() }
        val image = artwork
        if (image != null) Image(image.asImageBitmap(), summary, Modifier.size(128.dp))
        else {
            Text(card.fallback, fontSize = 32.sp, lineHeight = 40.sp, maxLines = 1)
            Text(summary)
        }
    }
}
