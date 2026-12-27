package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileEnrollment
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession

class NativeProfileTest {
    @Test fun enrollmentCannotReplaceNamedAccountAndSignInIsOffline() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "named-").toFile()
        val password = UUID.randomUUID().toString()
        val alias = "phone_owner"
        try {
            MobileEnrollment.begin(root.absolutePath).use { attempt ->
                attempt.cancel()
                assertThrows(MobileException.Locked::class.java) { attempt.scan() }
            }
            assertTrue(root.listFiles()!!.isEmpty())
            val original = MobileSession.register(root.absolutePath, alias, password, "My phone").use { phone ->
                val me = phone.identity()
                assertEquals(alias, me.loginName)
                assertTrue(phone.deviceOverview().siblings.isEmpty())
                phone.lock()
                me
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileEnrollment.begin(root.absolutePath).close()
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.open(root.absolutePath, password, null).close()
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.signIn(root.absolutePath, "wrong", password, null).close()
            }
            MobileSession.signIn(root.absolutePath, alias, password, null).use { phone ->
                assertEquals(original, phone.identity())
                assertFalse(phone.identity().connected)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun encryptedProfileSurvivesClosingTheNativeSession() {
        // Never open, replace or remove the user's installed profile.
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "binding-").toFile()
        val password = UUID.randomUUID().toString()
        val account = "12".repeat(16)
        try {
            val original = MobileSession.open(root.absolutePath, password, "Phone").use { phone ->
                val me = phone.identity()
                assertFalse(me.connected)
                phone.saveDraft(account, "offline draft", null)
                assertTrue(phone.inbox().people.single { it.accountId == account }.hasDraft)
                phone.lock()
                me
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.open(root.absolutePath, "incorrect password", null).close()
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                assertEquals(original, phone.identity())
                assertEquals("offline draft", phone.draft(account).text)
                phone.saveDraft(account, "", null)
                assertTrue(phone.draft(account).text.isEmpty())
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
