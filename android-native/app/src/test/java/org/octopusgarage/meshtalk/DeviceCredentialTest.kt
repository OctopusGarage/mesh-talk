package org.octopusgarage.meshtalk

import java.nio.file.Files
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.spec.GCMParameterSpec
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.DeviceUnlockBinding

class DeviceCredentialTest {
    private val key = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
    private val owner = DeviceUnlockBinding("a".repeat(32), "d".repeat(32), ULong.MAX_VALUE)
    private val secret = " 包含 spaces and Ünicode "
    private val slot = DeviceCredential.slot("Alice")
    private fun seal() = DeviceCredential.seal(
        slot, Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key) },
        owner, secret,
    )
    private fun read(bytes: ByteArray, name: String = slot): DevicePassword {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding").apply {
            init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, DeviceCredential.iv(bytes)))
        }
        return DeviceCredential.open(name, cipher, bytes)
    }

    @Test fun secretAndBindingOnlyRoundTripTogetherForTheOriginalLogin() {
        val bytes = seal()
        assertFalse(bytes.contentEquals(seal()))
        assertFalse(bytes.decodeToString().contains(secret))
        assertFalse(bytes.decodeToString().contains(owner.deviceId))
        assertFalse(slot.contains("Alice"))
        val opened = read(bytes)
        assertEquals(owner, opened.binding)
        assertEquals(secret, opened.password)
        assertFalse(opened.toString().contains(secret))
        assertThrows(Exception::class.java) { read(bytes, DeviceCredential.slot("Bob")) }
    }

    @Test fun damagedUnknownAndOversizedFilesCannotReturnAPassword() {
        val bytes = seal()
        for (i in listOf(0, 1, 14, bytes.lastIndex)) {
            val changed = bytes.clone().also { it[i] = (it[i].toInt() xor 1).toByte() }
            assertThrows(Exception::class.java) { read(changed) }
        }
        for (bad in listOf(byteArrayOf(), bytes.copyOf(12), ByteArray(8193))) {
            assertThrows(IllegalArgumentException::class.java) { DeviceCredential.iv(bad) }
        }
    }

    @Test fun abortedReplacementKeepsTheOldFileAndRemovesTheStagedCiphertext() {
        val root = Files.createTempDirectory("device-unlock-").toFile()
        try {
            val file = DeviceCredential.file(root, slot)
            assertFalse(DeviceCredential.configured(root))
            val previous = seal()
            DeviceCredential.publish(file, previous) {}
            assertTrue(DeviceCredential.configured(root))
            assertThrows(IllegalStateException::class.java) {
                DeviceCredential.publish(file, seal()) { error("expired") }
            }
            assertArrayEquals(previous, DeviceCredential.read(file))
            assertEquals(listOf(file), file.parentFile!!.listFiles()!!.toList())
            assertFalse(DeviceCredential.file(root, DeviceCredential.slot("Bob")).exists())
            file.writeBytes(ByteArray(8193))
            assertThrows(IllegalArgumentException::class.java) { DeviceCredential.read(file) }
        } finally {
            root.deleteRecursively()
        }
    }
}
