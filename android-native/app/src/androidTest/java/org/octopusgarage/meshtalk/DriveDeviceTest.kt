package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.DriveEdit
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.PhoneIdentity

class DriveDeviceTest {
    @Test fun aPickedDocumentNeedsTheOriginalDeviceReviewAndExactRevision() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "drive-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val source = app.cameraFiles.create(CaptureKind.Photo)
        val output = app.cameraFiles.create(CaptureKind.Photo)
        val data = ByteArray(ATTACHMENT_CHUNK + 19) { (it % 217).toByte() }
        source.file.writeBytes(data)
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Drive").use { phone ->
                val original = phone.identity()
                var me: PhoneIdentity? = original
                val drive = DriveController(app, scope, Dispatchers.IO.limitedParallelism(1),
                    { phone.takeIf { me != null } }, { me })
                suspend fun idle() = withTimeout(45_000) {
                    while (drive.view?.busy == true) delay(20)
                    checkNotNull(drive.view)
                }
                try {
                    withContext(Dispatchers.Main) {
                        drive.open()
                        idle()
                        drive.pick(DrivePicker.File) {}
                        drive.close()
                        me = null
                        drive.receive(DrivePicker.File, source.uri)
                        assertNull(drive.view)
                        me = original.copy(deviceId = "other")
                        drive.resumePicker()
                        me = original
                        drive.resumePicker()
                        assertNull(drive.view)
                        drive.open()
                        idle()
                        drive.pick(DrivePicker.File) {}
                        drive.close()
                        me = null
                        drive.receive(DrivePicker.File, source.uri)
                        me = original
                        drive.resumePicker()
                        val review = idle()
                        assertTrue(checkNotNull(review.page).items.isEmpty())
                        assertEquals(data.size.toLong(), review.review?.document?.bytes)
                        source.file.writeBytes(data + 1.toByte())
                        drive.confirm()
                        assertNotNull(idle().error)
                        source.file.writeBytes(data)
                        drive.pick(DrivePicker.File) {}
                        drive.receive(DrivePicker.File, source.uri)
                        idle()
                        drive.confirm()
                        val first = checkNotNull(idle().page).items.single()
                        assertEquals(data.size.toULong(), first.size)
                        drive.pick(DrivePicker.Export, first) {}
                        drive.receive(DrivePicker.Export, source.uri)
                        assertNotNull(idle().error)
                        assertArrayEquals(data, source.file.readBytes())
                        assertEquals(first, checkNotNull(idle().page).items.single())
                        drive.pick(DrivePicker.Export, first) {}
                        drive.receive(DrivePicker.Export, output.uri)
                        assertEquals(first, idle().review?.export)
                        drive.confirm()
                        assertNull(idle().error)
                        assertArrayEquals(data, output.file.readBytes())
                        drive.edit(DriveEdit.Rename(first.key(), "Reviewed.png"))
                        assertEquals("Reviewed.png", checkNotNull(idle().page).items.single().name)
                        drive.edit(DriveEdit.Trash(first.key()))
                        assertNotNull(idle().error)
                        drive.close()
                    }
                    assertTrue(phone.history(original.accountId, 10u).isEmpty())
                    phone.lock()
                } finally {
                    withContext(Dispatchers.Main) { drive.close(forgetPicker = true) }
                }
            }
        } finally {
            scope.cancel()
            app.cameraFiles.discard(source)
            app.cameraFiles.discard(output)
            root.deleteRecursively()
        }
    }
}
