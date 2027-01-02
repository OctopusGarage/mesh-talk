package org.octopusgarage.meshtalk

import android.graphics.BitmapFactory
import android.os.Build
import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class CallBoardDeviceTest {
    @Test fun desktopPayloadRoundTripsAndMalformedOrExcessFramesAreRejected() {
        val line = """{"kind":"add","board":"test","order":1,"drawing":{"kind":"arrow","color":"#0088ff","width":4,"points":[{"x":0,"y":0},{"x":75,"y":20}],"extra":"ignored"}}"""
        val frame = checkNotNull(decodeBoardFrame(line.encodeToByteArray()))
        val encoded = checkNotNull(frame.encode())
        assertEquals(frame, decodeBoardFrame(encoded))
        assertFalse(encoded.decodeToString().contains("extra"))
        assertFalse(frame.canSend(116 * 1024))
        val clear = BoardFrame("preview", "test")
        assertTrue(clear.canSend(116 * 1024))
        assertFalse(clear.canSend(128 * 1024 + 1))
        assertEquals(clear, decodeBoardFrame(checkNotNull(clear.encode())))
        for (malformed in listOf(
            line.replace("\"order\":1", "\"order\":\"1\""), line.replace("\"x\":75", "\"x\":1601"),
            line.replace("\"x\":75", "\"x\":1,\"x\":2"), line + "{}", line.dropLast(1),
            line.replace("\"width\":4", "\"width\":4e999"), """{"kind":"preview","board":"test"}""",
        )) assertNull(decodeBoardFrame(malformed.encodeToByteArray()))
        assertNull(decodeBoardFrame(ByteArray(16 * 1024 + 1)))
        assertNull(decodeBoardFrame(byteArrayOf(-1)))
    }

    @Test fun pngExportUsesTheChosenChatAndNeverReplacesItsDraft() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "sketch-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val points = listOf(BoardPoint(10.0, 60.0), BoardPoint(150.0, 60.0))
        val marks = listOf(
            BoardMark("caller", 1, BoardDrawing("pen", "#0088ff", 12.0, points)),
            BoardMark("callee", 1, BoardDrawing("text", "#414141", 4.0, listOf(BoardPoint(1600.0, 900.0)), "Blue")),
        )
        val png = BoardPicture(marks).png()
        try {
            val bitmap = BitmapFactory.decodeByteArray(png.bytes, 0, png.bytes.size)
            assertEquals(1600, bitmap.width)
            assertEquals(900, bitmap.height)
            assertEquals(0xff0088ff.toInt(), bitmap.getPixel(60, 60))
            assertEquals(-1, bitmap.getPixel(60, 90))
            bitmap.recycle()
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Sketch").use { phone ->
                val own = phone.identity().accountId
                val me = phone.identity()
                val files = AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1), { phone }, { me }) {}
                try {
                    phone.saveDraft(own, "Still editing", null)
                    withContext(Dispatchers.Main) {
                        files.sendSketch(CallSketch(own, "Self", marks), png)
                    }
                    assertEquals("Still editing", phone.draft(own).text)
                    val card = phone.history(own, 1u).single()
                    assertEquals("Mesh-Talk-Whiteboard.png", card.attachment?.name)
                    phone.exportFile(own, card.id).use { download ->
                        assertArrayEquals(png.bytes, download.readChunk())
                        assertTrue(download.readChunk().isEmpty())
                    }
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    phone.lock()
                }
            }
            if (Build.VERSION.SDK_INT >= 29 &&
                InstrumentationRegistry.getArguments().getString("mediaFixture") == "isolated") {
                val resolver = app.contentResolver
                val uri = resolver.saveBoardPng(png)
                try {
                    assertArrayEquals(png.bytes, resolver.openInputStream(uri)?.use { it.readBytes() })
                } finally {
                    assertEquals(1, resolver.delete(uri, null, null))
                }
            }
        } finally {
            png.preview.recycle()
            scope.cancel()
            root.deleteRecursively()
        }
        Unit
    }
}
