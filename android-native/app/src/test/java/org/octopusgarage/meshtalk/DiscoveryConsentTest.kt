package org.octopusgarage.meshtalk

import java.nio.file.Files
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.PhoneIdentity

class DiscoveryConsentTest {
    private fun user(account: String = "one", device: String = "mobile") =
        PhoneIdentity("User", null, account, device, false, false, false, noOfficeAccess())

    @Test fun aFreshSignInReadsOnlyAnExactChoiceForThisDeviceAndAccount() {
        val root = Files.createTempDirectory("nearby-choice").toFile()
        try {
            val first = DiscoveryConsent(root, user())
            assertEquals(DiscoveryMode.Manual, first.read())
            assertTrue(root.listFiles()!!.isEmpty())
            first.save(true)
            val same = DiscoveryConsent(root, user().copy(displayName = "New"))
            assertEquals(DiscoveryMode.AfterUnlock, same.read())
            assertEquals(DiscoveryMode.Manual, DiscoveryConsent(root, user(device = "another")).read())
            assertFalse(DiscoveryConsent(root, user(account = "two")).read() == DiscoveryMode.AfterUnlock)
            same.save(false)
            assertEquals(DiscoveryMode.Manual, first.read())
        } finally { root.deleteRecursively() }
    }

    @Test fun incompleteRecordsAndFailedWritesNeverEnableDiscovery() {
        val root = Files.createTempDirectory("nearby-guard").toFile()
        try {
            val first = DiscoveryConsent(root, user())
            first.save(true)
            val file = root.walkTopDown().single { it.isFile }
            file.writeBytes(ByteArray(31))
            assertEquals(DiscoveryMode.Unreadable, first.read())
            file.writeBytes(ByteArray(32))
            assertNotEquals(DiscoveryMode.AfterUnlock, first.read())
            first.save(false)
            assertEquals(DiscoveryMode.Manual, first.read())
            assertTrue(file.mkdir())
            assertThrows(Exception::class.java) { first.save(true) }
            assertEquals(DiscoveryMode.Unreadable, first.read())
        } finally { root.deleteRecursively() }
    }
}
