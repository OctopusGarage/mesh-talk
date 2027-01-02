package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import androidx.test.platform.app.InstrumentationRegistry
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class ImageTextDeviceTest {
    private fun sample(text: String = "MESH TALK 2027"): ByteArray {
        val bitmap = Bitmap.createBitmap(1200, 260, Bitmap.Config.ARGB_8888)
        return try {
            val canvas = Canvas(bitmap)
            canvas.drawColor(Color.WHITE)
            canvas.drawText(text, 80f, 165f, Paint(Paint.ANTI_ALIAS_FLAG).apply {
                color = Color.BLACK
                typeface = Typeface.MONOSPACE
                textSize = 118f
            })
            ByteArrayOutputStream().use {
                check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
                it.toByteArray()
            }
        } finally {
            bitmap.recycle()
        }
    }

    @Test fun readsMixedChineseAndEnglishAndRejectsABlankPage() = runBlocking(Dispatchers.IO) {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val result = ImageText.recognize(app, sample("手机 MESH 2027"), OcrLanguage.SimplifiedChinese)
        val compact = result.orEmpty().filterNot { it.isWhitespace() }
        assertEquals("手机MESH2027", compact)
        assertNull(ImageText.recognize(app, sample(""), OcrLanguage.English))
    }

    @Test fun readsOfflineAndRemovesModelsOnSuccessOrBadInput() = runBlocking(Dispatchers.IO) {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val stage = app.cacheDir.resolve("photo-recognition")
        val image = sample()
        assertEquals("MESH TALK 2027", ImageText.recognize(app, image, OcrLanguage.English))
        assertFalse(stage.exists())
        for (language in OcrLanguage.entries.drop(1)) {
            val result = ImageText.recognize(app, image, language)
            assertTrue(language.label, result?.contains("2027") == true)
            assertFalse(stage.exists())
        }
        assertThrows(IllegalArgumentException::class.java) {
            runBlocking { ImageText.recognize(app, byteArrayOf(1), OcrLanguage.English) }
        }
        assertFalse(stage.exists())
    }
}
