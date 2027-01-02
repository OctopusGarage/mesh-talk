package org.octopusgarage.meshtalk

import android.graphics.Color
import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class StickerPlaybackDeviceTest {
    @Test fun explicitPreviewPlaysOnceAndReleasesFramesWithoutChangingTheOriginal() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "animated-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        // Two 2x2 full-canvas APNG frames with 200 ms delays.
        val bytes = java.util.Base64.getDecoder().decode("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAACXBIWXMAAAABAAAAAQBPJcTWAAAACGFjVEwAAAACAAAAAYSKo+YAAAAaZmNUTAAAAAAAAAACAAAAAgAAAAAAAAAAAAEABQAA4wibPQAAABFJREFUeJxj+M/A8B+EGWAMAEfKB/lnWW63AAAAGmZjVEwAAAABAAAAAgAAAAIAAAAAAAAAAAABAAUAAHh7cekAAAAUZmRBVAAAAAJ4nGNgYPj/H4KhDAA/0gf51gDBTQAAAABJRU5ErkJggg==")
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Animation").use { phone ->
                val me = phone.identity()
                val own = me.accountId
                val marker = stickerName(bytes, "image/png", "Signal")
                phone.beginFile(own, marker, true).use {
                    it.writeChunk(bytes)
                    phone.submitFile(it)
                }
                val row = phone.history(own, 1u).single()
                val files = AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1), { phone }, { me }) {}
                suspend fun ready() = withTimeout(45_000L) {
                    while (files.view?.let { it.busy || it.status == null && it.error == null } == true) delay(20)
                }
                try {
                    withContext(Dispatchers.Main) {
                        files.open(own, "Self", row)
                        ready()
                        assertNull(files.view?.film)
                        files.preview()
                        ready()
                        val film = checkNotNull(files.view?.film)
                        val colors = mutableListOf<Int>()
                        film.play { colors.add(it.getPixel(0, 0)) }
                        assertEquals(listOf(Color.RED, Color.BLUE), colors)
                        files.stopSticker(film)
                        assertNull(files.view?.film)
                        assertTrue(files.view?.canReplay == true)
                        files.preview()
                        ready()
                        val next = checkNotNull(files.view?.film)
                        files.stopSticker(film)
                        assertSame(next, files.view?.film)
                        files.close()
                        assertNull(files.view)
                    }
                    assertArrayEquals(bytes, phone.attachmentPreview(own, row.id))
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    phone.lock()
                }
            }
        } finally {
            scope.cancel()
            root.deleteRecursively()
        }
        Unit
    }
}
