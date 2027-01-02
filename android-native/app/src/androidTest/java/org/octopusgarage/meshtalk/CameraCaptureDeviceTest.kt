package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.net.Uri
import androidx.core.content.FileProvider
import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.PhoneIdentity

class CameraCaptureDeviceTest {
    private val app get() = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication

    private fun writePhoto(uri: Uri) {
        val pixels = Bitmap.createBitmap(80, 60, Bitmap.Config.ARGB_8888)
        try {
            checkNotNull(app.contentResolver.openOutputStream(uri)).use {
                assertTrue(pixels.compress(Bitmap.CompressFormat.JPEG, 90, it))
            }
        } finally {
            pixels.recycle()
        }
    }

    @Test fun onlyCameraFilesCanBeSharedAndAbandonedResultsAreRetired() = runBlocking {
        val files = app.cameraFiles
        val authority = app.packageName + ".camera"
        assertThrows(IllegalArgumentException::class.java) {
            FileProvider.getUriForFile(app, authority, app.cacheDir.resolve("unrelated.jpg"))
        }
        assertThrows(IllegalArgumentException::class.java) {
            FileProvider.getUriForFile(app, authority, app.noBackupFilesDir.resolve("identity"))
        }
        val photo = files.create(CaptureKind.Photo)
        try {
            assertEquals(authority, photo.uri.authority)
            writePhoto(photo.uri)
            val size = checkNotNull(files.finish(photo).await())
            assertTrue(size > 0)
            assertEquals(photo.file.length(), size)
            assertNotNull(app.contentResolver.openInputStream(photo.uri)?.use { it.read() })
        } finally {
            files.discard(photo).join()
        }
        assertFalse(photo.file.exists())
        val video = files.create(CaptureKind.Video)
        try {
            assertNotEquals(photo.uri, video.uri)
            video.file.writeText("not a video")
            assertNull(files.finish(video).await())
            assertFalse(video.file.exists())
        } finally {
            files.discard(video).join()
        }
        val empty = files.create(CaptureKind.Photo)
        try {
            assertNull(files.finish(empty).await())
            assertFalse(empty.file.exists())
        } finally {
            files.discard(empty).join()
        }
    }

    @Test fun returningFromTheCameraRequiresTheOriginalDeviceAndExplicitReview() = runBlocking {
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "camera-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Camera").use { phone ->
                val original = phone.identity()
                val own = original.accountId
                var identity: PhoneIdentity? = original
                val files = withContext(Dispatchers.Main) {
                    AttachmentController(app, scope, Dispatchers.IO, { phone.takeIf { identity != null } }, { identity }) {}
                }
                suspend fun launchPhoto(): Uri {
                    val result = CompletableDeferred<Uri>()
                    withContext(Dispatchers.Main) {
                        files.open(own, "Self")
                        val target = checkNotNull(files.view).target
                        files.capture(target, CaptureKind.Photo, false) { _, _ -> fail("permission denied") }
                        assertEquals(R.string.camera_denied, files.view?.error)
                        files.capture(target, CaptureKind.Photo, true) { kind, uri ->
                            assertEquals(CaptureKind.Photo, kind)
                            result.complete(uri)
                        }
                    }
                    return withTimeout(10_000) { result.await() }
                }
                suspend fun assertRemoved(uri: Uri) {
                    val path = app.cacheDir.resolve("camera-output").resolve(checkNotNull(uri.lastPathSegment))
                    withTimeout(10_000) { while (path.exists()) delay(20) }
                }
                try {
                    val cancelled = launchPhoto()
                    withContext(Dispatchers.Main) {
                        files.captured(CaptureKind.Photo, false)
                        assertFalse(checkNotNull(files.view).selected)
                        files.close()
                    }
                    assertRemoved(cancelled)

                    val stale = launchPhoto()
                    writePhoto(stale)
                    withContext(Dispatchers.Main) {
                        files.close() // Lock while the camera is open.
                        identity = original.copy(deviceId = "another device")
                        files.resumePicker()
                        assertTrue(files.availableForShare)
                        identity = original
                        files.captured(CaptureKind.Photo, true)
                        assertNull(files.view)
                    }
                    assertRemoved(stale)

                    val photo = launchPhoto()
                    writePhoto(photo)
                    val originalBytes = checkNotNull(app.contentResolver.openInputStream(photo)).use { it.readBytes() }
                    withContext(Dispatchers.Main) {
                        files.close()
                        identity = null
                        files.captured(CaptureKind.Video, true)
                        files.receive(cancelled)
                        assertNull(files.view)
                        files.captured(CaptureKind.Photo, true)
                        assertNull(files.view)
                        identity = original
                        files.resumePicker()
                        withTimeout(10_000) { while (files.view?.busy == true) delay(20) }
                        val review = checkNotNull(files.view)
                        assertEquals(own, review.target.conversation)
                        assertEquals(originalBytes.size.toLong(), review.bytes)
                        assertTrue(review.canConfirm && review.outgoingPhoto)
                    }
                    assertTrue(phone.history(own, 2u).isEmpty())
                    withContext(Dispatchers.Main) {
                        files.confirm()
                        withTimeout(30_000) { while (files.view?.busy == true) delay(20) }
                        assertEquals(R.string.file_queued, files.view?.result)
                        files.close()
                    }
                    assertRemoved(photo)
                    val row = phone.history(own, 2u).single()
                    // Ordinary previews are derived images. Export owns the
                    // original JPEG, including after capture cleanup.
                    val preview = AvatarImage.preview(phone.attachmentPreview(own, row.id))
                    try {
                        assertEquals(80, preview.width)
                        assertEquals(60, preview.height)
                    } finally {
                        preview.recycle()
                    }
                    phone.exportFile(own, row.id).use { download ->
                        assertArrayEquals(originalBytes, download.readChunk())
                        assertTrue(download.readChunk().isEmpty())
                    }
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    scope.coroutineContext.job.cancelAndJoin()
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
