package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.io.IOException
import java.nio.file.Files
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class VideoPlaybackDeviceTest {
    @Test fun seekReadsUseTheVerifiedStreamAndCannotSurviveLock() {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "video-").toFile()
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Clips").use { phone ->
                val id = phone.identity().accountId
                val bytes = "0000ftypisom-test-payload".encodeToByteArray()
                phone.beginFile(id, "camera.mp4", false).use {
                    it.writeChunk(bytes)
                    phone.submitFile(it)
                }
                val row = phone.history(id, 1u).single()
                assertTrue(checkNotNull(row.attachment).matchesVideo(bytes))
                phone.exportFile(id, row.id).use { stream ->
                    AttachmentVideoSource(stream, bytes.size.toLong()).use { input ->
                        val data = ByteArray(8)
                        assertEquals(3, input.readAt(bytes.size - 3L, data, 2, 6))
                        assertArrayEquals("oad".encodeToByteArray(), data.copyOfRange(2, 5))
                        assertEquals(-1, input.readAt(input.size, data, 0, 8))
                        assertEquals(4, input.readAt(4, data, 2, 4))
                        assertArrayEquals("ftyp".encodeToByteArray(), data.copyOfRange(2, 6))
                        phone.lock()
                        assertThrows(IOException::class.java) { input.readAt(0, data, 0, 1) }
                    }
                }
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
