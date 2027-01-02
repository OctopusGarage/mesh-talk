package org.octopusgarage.meshtalk

import com.google.zxing.BinaryBitmap
import com.google.zxing.RGBLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

// A decoded value is untrusted text. Never dispatch a URL, payment, Wi-Fi
// request or device link from a camera image or a chat attachment.
internal fun decodeImageQr(width: Int, height: Int, pixels: IntArray): String? {
    if (width !in 1..1536 || height !in 1..1536 || pixels.size != width * height) return null
    val luma = RGBLuminanceSource(width, height, pixels)
    for (source in listOf(luma, luma.invert())) {
        try {
            val text = QRCodeReader().decode(BinaryBitmap(HybridBinarizer(source))).text
            return text?.takeIf { it.length in 1..8192 && it.isNotBlank() }
        } catch (_: ReaderException) {
            // Some QR designs reverse the foreground and background.
        }
    }
    return null
}
