package org.octopusgarage.meshtalk

import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.PhoneIdentity

class QuickReturnTest {
    @Test fun theOriginalDeadlineAndScreenLockTakePrecedenceOverResume() {
        val window = ReturnWindow(50_000L, nearby = true)
        assertTrue(window.accepts(50_000L, unlocked = true))
        assertTrue(window.accepts(79_999L, unlocked = true))
        assertFalse(window.accepts(49_999L, unlocked = true))
        assertFalse(window.accepts(50_001L, unlocked = false))
        assertFalse(window.accepts(80_000L, unlocked = true))
        assertFalse(window.accepts(180_000L, unlocked = true))
    }

    @Test fun localChoicesAreIndependentAndCorruptionCannotDelayLock() {
        val root = Files.createTempDirectory("lock-choice").toFile()
        val me = PhoneIdentity("User", null, "one", "phone", false, false, false, noOfficeAccess())
        try {
            val consent = ReturnConsent(root, me)
            assertEquals(LockDelay.Immediate, consent.read())
            assertTrue(root.listFiles()!!.isEmpty())
            consent.save(true)
            assertEquals(LockDelay.Short, ReturnConsent(root, me).read())
            assertEquals(LockDelay.Immediate, ReturnConsent(root, me.copy(accountId = "other")).read())
            assertEquals(LockDelay.Immediate, ReturnConsent(root, me.copy(deviceId = "other")).read())
            assertEquals(DiscoveryMode.Manual, DiscoveryConsent(root, me).read())
            val file = root.walkTopDown().single { it.isFile }
            DiscoveryConsent(root, me).save(true)
            file.writeBytes(ByteArray(33))
            assertEquals(LockDelay.Unreadable, consent.read())
            file.writeBytes(ByteArray(32))
            assertEquals(LockDelay.Immediate, consent.read())
            consent.save(false)
            assertFalse(file.exists())
            assertEquals(DiscoveryMode.AfterUnlock, DiscoveryConsent(root, me).read())
        } finally { root.deleteRecursively() }
    }
}
