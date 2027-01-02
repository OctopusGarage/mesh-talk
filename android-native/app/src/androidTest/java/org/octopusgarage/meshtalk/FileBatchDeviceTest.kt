package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.PhoneIdentity

class FileBatchDeviceTest {
    @Test fun documentGrantsSurviveOnlyTheExpectedReturnAndEachSlotIsUsedOnce() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "file-batch-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val samples = mutableListOf<CameraOutput>()
        try {
            repeat(3) { index ->
                val source = app.cameraFiles.create(CaptureKind.Photo)
                samples.add(source)
                source.file.writeBytes(ByteArray(64 + index) { (it + index).toByte() })
            }
            val uris = samples.map { it.uri }
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Batch").use { phone ->
                val original = phone.identity()
                val own = original.accountId
                var signedIn: PhoneIdentity? = original
                val files = withContext(Dispatchers.Main) {
                    AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1),
                        { phone.takeIf { signedIn != null } }, { signedIn }) {}
                }
                suspend fun idle() = withTimeout(45_000) { while (files.view?.busy == true) delay(20) }
                try {
                    val batch = withContext(Dispatchers.Main) {
                        files.open(own, "Self")
                        files.pick(false) {}
                        files.receiveDocuments(listOf(uris[0], uris[0]))
                        assertEquals(R.string.file_selection_limit, files.view?.error)
                        files.pick(false) {}
                        files.close()
                        signedIn = null
                        files.receiveDocuments(uris)
                        assertNull(files.view)
                        signedIn = original.copy(deviceId = "another-device")
                        files.resumePicker()
                        signedIn = original
                        files.resumePicker()
                        assertNull(files.view)
                        assertTrue(files.availableForShare)
                        files.open(own, "Self")
                        files.pick(false) {}
                        files.close()
                        signedIn = null
                        files.receiveDocuments(uris)
                        signedIn = original
                        files.resumePicker()
                        idle()
                        checkNotNull(files.view?.batch)
                    }
                    assertEquals(listOf(64L, 65L, 66L), batch.items.map { it.bytes })
                    assertTrue(phone.history(own, 8u).isEmpty())
                    // Replace a document after the review, before confirmation.
                    samples[1].file.appendBytes(byteArrayOf(19))
                    withContext(Dispatchers.Main) {
                        files.confirm()
                        files.confirm()
                        idle()
                        assertEquals(listOf(R.string.file_queued, R.string.file_interrupted), batch.receipts)
                    }
                    assertEquals(1, phone.history(own, 8u).size)
                    withContext(Dispatchers.Main) {
                        files.confirm()
                        idle()
                        assertTrue(batch.complete)
                        files.confirm()
                        idle()
                    }
                    val rows = phone.history(own, 8u)
                    assertEquals(2, rows.size)
                    val contents = rows.map { row ->
                        phone.exportFile(own, row.id).use { stream ->
                            val bytes = stream.readChunk()
                            assertTrue(stream.readChunk().isEmpty())
                            bytes.toList()
                        }
                    }
                    assertEquals(listOf(0, 2).map { samples[it].file.readBytes().toList() }.toSet(), contents.toSet())
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    phone.lock()
                }
            }
        } finally {
            scope.cancel()
            for (entry in samples) app.cameraFiles.discard(entry).join()
            root.deleteRecursively()
        }
        Unit
    }
}
