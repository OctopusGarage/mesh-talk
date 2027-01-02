package org.octopusgarage.meshtalk

import com.google.zxing.BarcodeFormat
import com.google.zxing.EncodeHintType
import com.google.zxing.qrcode.QRCodeWriter
import org.junit.Assert.*
import org.junit.Test

class ImageQrTest {
    @Test fun codeRemainsPlainTextInEitherPolarity() {
        val text = "https://example.invalid/手机?item=42"
        val matrix = QRCodeWriter().encode(text, BarcodeFormat.QR_CODE, 256, 256,
            mapOf(EncodeHintType.CHARACTER_SET to "UTF-8"))
        val pixels = IntArray(256 * 256) { if (matrix[it % 256, it / 256]) 0xff000000.toInt() else -1 }
        assertEquals(text, decodeImageQr(256, 256, pixels))
        for (i in pixels.indices) pixels[i] = pixels[i] xor 0xffffff
        assertEquals(text, decodeImageQr(256, 256, pixels))
    }

    @Test fun rejectsBlankImagesAndInvalidDimensionsBeforeAllocating() {
        assertNull(decodeImageQr(64, 64, IntArray(4096) { -1 }))
        assertNull(decodeImageQr(256, 256, IntArray(1)))
        assertNull(decodeImageQr(Int.MAX_VALUE, Int.MAX_VALUE, IntArray(1)))
        assertNull(decodeImageQr(0, 0, IntArray(0)))
    }
}
