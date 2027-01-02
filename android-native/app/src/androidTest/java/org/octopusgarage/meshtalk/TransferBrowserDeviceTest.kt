package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class TransferBrowserDeviceTest {
    @Test fun openingACardRechecksTheSessionAndLockRetiresThePreviousList() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "transfers-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Trail").use { phone ->
                val me = phone.identity()
                phone.beginFile(me.accountId, "trail.txt", false).use { transfer ->
                    transfer.writeChunk(byteArrayOf(4, 5, 6))
                    phone.submitFile(transfer)
                }
                withContext(Dispatchers.Main) {
                    val io = Dispatchers.IO.limitedParallelism(1)
                    var session: MobileSession? = phone
                    val files = AttachmentController(app, scope, io, { session }, { me }) {}
                    val browser = TransferBrowser(MessageAccess(io, { session }) {}, files)
                    try {
                        browser.open()
                        val position = checkNotNull(browser.position)
                        val section = checkNotNull(browser.read(position)).sections.single()
                        val row = checkNotNull(section.page).items.single()
                        assertEquals("trail.txt", row.card.name)
                        assertTrue(checkNotNull(row.status).ready)
                        assertFalse(browser.select(position, section.source, "Trail", "ee".repeat(32)))
                        assertNull(files.view)
                        assertTrue(browser.select(position, section.source, "Trail", row.id))
                        assertEquals(row.id, files.view?.target?.message)
                        files.close()
                        assertSame(position, browser.position)
                        session = null
                        assertNull(browser.read(position))
                        assertFalse(browser.select(position, section.source, "Trail", row.id))
                        browser.close()
                        session = phone
                        browser.open()
                        assertFalse(browser.select(position, section.source, "Trail", row.id))
                        assertNull(browser.read(position))
                        assertNull(files.view)
                    } finally {
                        browser.close()
                        files.clear()
                    }
                }
                phone.lock()
            }
        } finally {
            scope.cancel()
            root.deleteRecursively()
        }
    }
}
