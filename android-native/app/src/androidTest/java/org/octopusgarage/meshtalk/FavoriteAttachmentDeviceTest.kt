package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.graphics.Color
import androidx.test.platform.app.InstrumentationRegistry
import java.io.ByteArrayOutputStream
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.*

class FavoriteAttachmentDeviceTest {
    @Test fun retainedPhotoCanBeSavedWithoutTheChatAndAnOldPickerCannotExportAfterRemoval() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "favorite-file-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val output = app.cameraFiles.create(CaptureKind.Photo)
        try {
            val bitmap = Bitmap.createBitmap(180, 120, Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(Color.BLUE)
            val bytes = ByteArrayOutputStream().use {
                check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it))
                it.toByteArray()
            }
            bitmap.recycle()
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Favorites").use { phone ->
                val me = phone.identity()
                val own = me.accountId
                phone.beginFile(own, "Sky.png", true).use {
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
                        files.saveFavorite()
                        ready()
                        assertTrue(files.view?.savedFavorite == true)
                        files.close()
                    }
                    val page = phone.messageWindow(own, null)
                    phone.clearLocalHistory(own, page.historyRevision, row.id)
                    val saved = phone.favorites("Sky", 0u).items.single()
                    val line = saved.messages.single()
                    val selection = FavoriteAttachmentRef("Sky", 0u, saved.version, line.messageId)
                    withContext(Dispatchers.Main) {
                        files.openFavorite(selection, checkNotNull(line.attachment), "Self")
                        ready()
                        files.preview()
                        ready()
                        assertEquals(180, files.view?.preview?.width)
                        files.pick(false) {}
                        files.receive(output.uri)
                        ready()
                        assertTrue(files.view?.canConfirm == true)
                        files.confirm()
                        ready()
                        assertEquals(R.string.file_saved, files.view?.result)
                        files.close()
                    }
                    assertArrayEquals(bytes, output.file.readBytes())
                    output.file.writeBytes(byteArrayOf(7))
                    withContext(Dispatchers.Main) {
                        files.openFavorite(selection, checkNotNull(line.attachment), "Self")
                        ready()
                        files.pick(false) {}
                        files.close()
                    }
                    phone.removeFavorite(saved.version)
                    withContext(Dispatchers.Main) {
                        files.receive(output.uri)
                        ready()
                        assertFalse(files.view?.canConfirm == true)
                    }
                    assertArrayEquals(byteArrayOf(7), output.file.readBytes())
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    phone.lock()
                }
            }
        } finally {
            scope.cancel()
            app.cameraFiles.discard(output).join()
            root.deleteRecursively()
        }
        Unit
    }
}
