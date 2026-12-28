package org.octopusgarage.meshtalk

import java.io.DataInputStream
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import uniffi.mesh_talk_mobile.PhoneIdentity

internal enum class DiscoveryMode { Manual, AfterUnlock, Unreadable }

// A phone preference, outside synced account documents and portable archives.
// The phone's serial I/O dispatcher owns this slot and its one staging file.
internal class DiscoveryConsent(root: File, me: PhoneIdentity) {
    private fun digest(value: String) = MessageDigest.getInstance("SHA-256").digest(value.encodeToByteArray())
    private val slot = digest("nearby-v1:${me.deviceId}").joinToString("") {
        (it.toInt() and 255).toString(16).padStart(2, '0')
    }
    private val file = File(File(root, "nearby-after-unlock"), slot)
    private val expected = digest("allow-v1:${me.deviceId}:${me.accountId}")

    fun read(): DiscoveryMode = try {
        when {
            Files.notExists(file.toPath()) -> DiscoveryMode.Manual
            !file.isFile || file.length() != expected.size.toLong() -> DiscoveryMode.Unreadable
            else -> DataInputStream(file.inputStream()).use { input ->
                val saved = ByteArray(expected.size)
                input.readFully(saved)
                if (input.read() == -1 && saved.contentEquals(expected)) DiscoveryMode.AfterUnlock
                else DiscoveryMode.Manual
            }
        }
    } catch (_: Exception) {
        DiscoveryMode.Unreadable
    }

    fun save(enabled: Boolean) {
        val target = file.toPath()
        val pending = target.resolveSibling("$slot.pending")
        if (enabled) {
            Files.createDirectories(target.parent)
            try {
                pending.toFile().outputStream().use { out ->
                    out.write(expected)
                    out.fd.sync()
                }
                Files.move(pending, target, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
            } finally {
                Files.deleteIfExists(pending)
            }
        } else {
            Files.deleteIfExists(target)
            Files.deleteIfExists(pending)
        }
        check(read() == if (enabled) DiscoveryMode.AfterUnlock else DiscoveryMode.Manual)
    }
}
