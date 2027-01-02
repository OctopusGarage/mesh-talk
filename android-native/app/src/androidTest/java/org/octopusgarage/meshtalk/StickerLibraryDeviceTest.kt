package org.octopusgarage.meshtalk

import android.graphics.Color
import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class StickerLibraryDeviceTest {
    @Test fun saveTagResendAndRemoveDoNotReplaceMessageContent() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "my-stickers-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val bytes = java.util.Base64.getDecoder().decode("iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAACXBIWXMAAAABAAAAAQBPJcTWAAAACGFjVEwAAAACAAAAAYSKo+YAAAAaZmNUTAAAAAAAAAACAAAAAgAAAAAAAAAAAAEABQAA4wibPQAAABFJREFUeJxj+M/A8B+EGWAMAEfKB/lnWW63AAAAGmZjVEwAAAABAAAAAgAAAAIAAAAAAAAAAAABAAUAAHh7cekAAAAUZmRBVAAAAAJ4nGNgYPj/H4KhDAA/0gf51gDBTQAAAABJRU5ErkJggg==")
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Saved").use { phone ->
                val me = phone.identity()
                val own = me.accountId
                phone.beginFile(own, stickerName(bytes, "image/png", "Signal"), true).use {
                    it.writeChunk(bytes)
                    phone.submitFile(it)
                }
                val row = phone.history(own, 1u).single()
                val files = AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1), { phone }, { me }) {}
                suspend fun ready() = withTimeout(45_000L) {
                    while (files.view?.let { it.busy || it.receiving && it.status == null && it.error == null } == true) delay(20)
                }
                try {
                    withContext(Dispatchers.Main) {
                        files.open(own, "Self", row)
                        ready()
                        files.saveSticker()
                        ready()
                        assertTrue(files.view?.stickerSaved == true)
                        files.close()
                        val stickers = files.stickers
                        val saved = checkNotNull(stickers.page(0u)).items.single()
                        val preview = checkNotNull(stickers.preview(saved))
                        assertEquals("Signal", preview.card.label)
                        assertEquals(Color.RED, preview.image.getPixel(0, 0))
                        assertTrue(stickers.tag(saved, "Private"))
                        assertNull(stickers.preview(saved))
                        assertFalse(stickers.remove(saved))
                        val edited = checkNotNull(stickers.page(0u)).items.single()
                        assertEquals("Private", stickers.preview(edited)?.tag)
                        files.open(own, "Self")
                        ready()
                        files.sendSticker(checkNotNull(files.view).target, edited)
                        ready()
                        assertEquals(R.string.file_queued, files.view?.result)
                        files.close()
                        assertTrue(stickers.remove(edited))
                        assertTrue(checkNotNull(stickers.page(0u)).items.isEmpty())
                    }
                    val message = phone.history(own, 2u)
                    assertEquals(2, message.size)
                    assertEquals("Signal", message.first().attachment?.sticker?.label)
                    assertArrayEquals(bytes, phone.attachmentPreview(own, message.first().id))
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
