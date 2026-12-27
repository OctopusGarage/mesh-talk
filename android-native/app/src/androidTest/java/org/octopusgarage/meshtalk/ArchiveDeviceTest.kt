package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileArchive
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.newArchiveKey

class ArchiveDeviceTest {
    @Test fun anOfflineArchiveRestoresTheAccountWithFreshLocalCredentialsAndDevice() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "archive-").toFile()
        val first = root.resolve("first").absolutePath
        val second = root.resolve("second").absolutePath
        try {
            val oldPassword = UUID.randomUUID().toString()
            val newPassword = UUID.randomUUID().toString()
            val identity = MobileSession.open(first, oldPassword, "Traveller").use { phone ->
                val me = phone.identity()
                phone.send(me.accountId, "Hilltop", null, "ab".repeat(32))
                phone.lock()
                me
            }
            val key = newArchiveKey()
            MobileArchive.begin(second).use { restore ->
                MobileArchive.begin(first).use { backup ->
                    val info = backup.prepare(null, oldPassword, null, key, false)
                    assertEquals(identity.accountId, info.accountId)
                    assertEquals(1uL, info.messages)
                    var bytes = 0uL
                    while (true) {
                        val chunk = backup.readChunk()
                        if (chunk.isEmpty()) break
                        restore.writeChunk(chunk)
                        bytes += chunk.size.toULong()
                    }
                    assertEquals(info.bytes, bytes)
                }
                assertTrue(runCatching { restore.inspect(newArchiveKey()) }.isFailure)
                assertEquals(identity.accountId, restore.inspect(key).accountId)
                assertNotEquals(identity.deviceId, restore.restore("traveller", newPassword))
            }
            MobileSession.signIn(second, "traveller", newPassword, null).use { phone ->
                val me = phone.identity()
                assertFalse(me.connected)
                assertNotEquals(identity.deviceId, me.deviceId)
                assertEquals(identity.accountId, me.accountId)
                assertEquals("Hilltop", phone.history(me.accountId, 2u).single().text)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
