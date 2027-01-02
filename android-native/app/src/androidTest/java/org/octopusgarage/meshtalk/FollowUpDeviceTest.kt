package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.FollowUpRef
import uniffi.mesh_talk_mobile.MobileSession

class FollowUpDeviceTest {
    @Test fun completionAndUndoRequireTheSameReadableMessageOnThisPhone() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "follow-up-").toFile()
        val password = UUID.randomUUID().toString()
        var current: MobileSession? = null
        val access = MessageAccess(Dispatchers.IO.limitedParallelism(1), { current }) {
            fail("A private flag should not refresh the entire inbox")
        }
        val flags = FollowUpController(access)
        try {
            val ref = MobileSession.open(root.absolutePath, password, "Flags").use { phone ->
                current = phone
                val own = phone.identity().accountId
                val id = phone.send(own, "Bring lunch", null, "ce".repeat(32))
                val ref = FollowUpRef(own, id)
                assertEquals(false, flags.status(ref))
                assertTrue(flags.set(ref, true))
                assertEquals("Bring lunch", flags.load(0u)?.items?.single()?.preview)
                current = null
                assertNull(flags.load(0u))
                assertNull(flags.resolve(ref))
                assertFalse(flags.set(ref, false))
                phone.lock()
                ref
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                current = phone
                assertEquals(ref.target, flags.resolve(ref)?.person?.accountId)
                assertTrue(flags.set(ref, false))
                assertTrue(checkNotNull(flags.load(0u)).items.isEmpty())
                assertTrue(flags.set(ref, true))
                val page = phone.messageWindow(ref.target, null)
                phone.clearLocalHistory(ref.target, page.historyRevision, ref.messageId)
                val missing = checkNotNull(flags.load(0u)).items.single()
                assertNull(missing.preview)
                assertEquals("", missing.title)
                assertNull(flags.resolve(ref))
                assertTrue(flags.set(ref, false))
                assertFalse(flags.set(ref, true))
                assertEquals(false, flags.status(ref))
                current = null
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
        Unit
    }
}
