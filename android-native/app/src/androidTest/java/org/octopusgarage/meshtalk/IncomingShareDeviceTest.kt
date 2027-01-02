package org.octopusgarage.meshtalk

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test

class IncomingShareDeviceTest {
    @Test fun onlyPlainTextOrOneExplicitlyGrantedStreamCanReachThePicker() {
        fun text(value: String) = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, value)
        }
        val message = text("中文 link")
        assertEquals("中文 link", (readShare(message) as ShareInput.Text).body)
        assertNull(readShare(text("  ")))
        assertNull(readShare(text("文".repeat(2731))))
        assertNull(readShare(Intent(message).setAction(Intent.ACTION_VIEW)))
        assertNull(readShare(Intent(message).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)))
        val file = Uri.parse("content://example.invalid/document/10")
        val stream = Intent(Intent.ACTION_SEND).apply {
            type = "image/jpeg"
            putExtra(Intent.EXTRA_STREAM, file)
            putExtra(Intent.EXTRA_TEXT, "Untrusted extra link")
        }
        assertNull(readShare(stream))
        stream.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        val selection = readShare(stream) as ShareInput.Document
        assertEquals(listOf(file), selection.sources)
        assertTrue(selection.photo)
        assertFalse(hasReadGrant(InstrumentationRegistry.getInstrumentation().targetContext, file))
        assertNull(readShare(Intent(stream).putExtra(Intent.EXTRA_STREAM, Uri.parse("file:///tmp/one"))))
        assertNull(readShare(Intent(stream).setAction(Intent.ACTION_SEND_MULTIPLE)))
        assertNull(readShare(Intent(stream).putExtra(Intent.EXTRA_STREAM, "malformed")))
        assertNull(readShare(Intent(stream).apply {
            clipData = ClipData.newRawUri("test", Uri.parse("content://example.invalid/other"))
        }))
        stream.clipData = ClipData.newRawUri("test", file)
        assertNotNull(readShare(stream))
        stream.clipData!!.addItem(ClipData.Item(file))
        assertNull(readShare(stream))
    }
}
