package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class PhotoEditDeviceTest {
    @Test fun transformedMarksMatchTheReviewedPixelsAndOriginalRemainsIntact() {
        val original = Bitmap.createBitmap(400, 200, Bitmap.Config.ARGB_8888)
        original.eraseColor(Color.WHITE)
        val draft = PhotoDraft(400, 200)
            .applyEdit(PhotoTool.Cover, listOf(PhotoPoint(0f, 0f), PhotoPoint(.5f, 1f)))
            .applyEdit(PhotoTool.Rotate)
            .applyEdit(PhotoTool.Crop, listOf(PhotoPoint(.1f, .25f), PhotoPoint(.9f, .75f)))
        val photo = PhotoEdit(original, draft).finish()
        val image = photo.preview
        assertEquals(160, image.width)
        assertEquals(200, image.height)
        assertTrue(Color.red(image.getPixel(80, 50)) < 8)
        assertTrue(Color.red(image.getPixel(80, 150)) > 245)
        assertEquals(Color.WHITE, original.getPixel(80, 50))
        image.recycle()
        original.recycle()
    }

    @Test fun sendsOnlyTheReviewedCopyEvenIfTheOriginalIsReplaced() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "edited-photo-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val source = app.cameraFiles.create(CaptureKind.Photo)
        try {
            val bitmap = Bitmap.createBitmap(600, 300, Bitmap.Config.ARGB_8888)
            bitmap.eraseColor(Color.BLUE)
            Canvas(bitmap).drawCircle(90f, 90f, 64f, Paint().apply { color = Color.RED })
            source.file.outputStream().use { check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, it)) }
            bitmap.recycle()
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Photo").use { phone ->
                val me = phone.identity()
                val files = AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1), { phone }, { me }) {}
                suspend fun idle() = withTimeout(45_000L) { while (files.view?.busy == true) delay(20) }
                try {
                    val edited = withContext(Dispatchers.Main) {
                        files.open(me.accountId, "Self")
                        files.pick(true) {}
                        files.receive(source.uri)
                        idle()
                        assertTrue(checkNotNull(files.view).canEditPhoto)
                        files.startEdit()
                        idle()
                        val page = checkNotNull(files.view)
                        assertFalse(page.canConfirm)
                        files.cancelEdit(page)
                        assertTrue(checkNotNull(files.view).canConfirm)
                        files.startEdit()
                        idle()
                        val image = checkNotNull(files.view?.editor)
                        val draft = PhotoDraft(image.width, image.height).applyEdit(PhotoTool.Rotate)
                        files.applyEdit(PhotoEdit(image, draft))
                        idle()
                        val review = checkNotNull(files.view)
                        assertTrue(review.canConfirm)
                        assertFalse(review.canChooseSticker)
                        checkNotNull(review.edited)
                    }
                    assertTrue(phone.history(me.accountId, 2u).isEmpty())
                    source.file.writeBytes(byteArrayOf(1))
                    withContext(Dispatchers.Main) {
                        files.confirm()
                        idle()
                        assertEquals(R.string.file_queued, files.view?.result)
                    }
                    val row = phone.history(me.accountId, 2u).single()
                    assertEquals("edited.jpg", row.attachment?.name)
                    // The preview is a bounded static raster. Only an export
                    // represents the exact payload received by the peer.
                    phone.exportFile(me.accountId, row.id).use { export ->
                        assertArrayEquals(edited.bytes, export.readChunk())
                        assertTrue(export.readChunk().isEmpty())
                    }
                    val bytes = phone.attachmentPreview(me.accountId, row.id)
                    val check = BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
                    assertEquals(300, check.width)
                    assertEquals(600, check.height)
                    check.recycle()
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    phone.lock()
                }
            }
        } finally {
            scope.cancel()
            app.cameraFiles.discard(source).join()
            root.deleteRecursively()
        }
        Unit
    }
}
