package org.octopusgarage.meshtalk

import java.io.DataInputStream
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import uniffi.mesh_talk_mobile.PhoneIdentity

internal enum class DiscoveryMode { Manual, AfterUnlock, Unreadable }
internal enum class LockDelay { Immediate, Short, Unreadable }

// Preserve the original Nearby marker and give each additional choice its
// own namespace. Neither authorization can be substituted for the other.
internal class DiscoveryConsent(root: File, me: PhoneIdentity) : DeviceChoice<DiscoveryMode>(
    root, me, "nearby-after-unlock", "nearby-v1", "allow-v1",
    DiscoveryMode.Manual, DiscoveryMode.AfterUnlock, DiscoveryMode.Unreadable,
)

internal class ReturnConsent(root: File, me: PhoneIdentity) : DeviceChoice<LockDelay>(
    root, me, "quick-return", "return-v1", "return-30s-v1",
    LockDelay.Immediate, LockDelay.Short, LockDelay.Unreadable,
)

// A phone preference, outside synced account documents and portable archives.
// The phone's serial I/O dispatcher owns each slot and its one staging file.
internal abstract class DeviceChoice<T>(
    root: File, me: PhoneIdentity, folder: String, namespace: String, grant: String,
    private val off: T, private val on: T, private val unreadable: T,
) {
    private fun digest(value: String) = MessageDigest.getInstance("SHA-256").digest(value.encodeToByteArray())
    private val slot = digest("$namespace:${me.deviceId}").joinToString("") {
        (it.toInt() and 255).toString(16).padStart(2, '0')
    }
    private val file = File(File(root, folder), slot)
    private val expected = digest("$grant:${me.deviceId}:${me.accountId}")

    fun read(): T = try {
        when {
            Files.notExists(file.toPath()) -> off
            !file.isFile || file.length() != expected.size.toLong() -> unreadable
            else -> DataInputStream(file.inputStream()).use { input ->
                val saved = ByteArray(expected.size)
                input.readFully(saved)
                if (input.read() == -1 && saved.contentEquals(expected)) on
                else off
            }
        }
    } catch (_: Exception) {
        unreadable
    }

    fun update(enabled: Boolean): Pair<Boolean, T> = try {
        save(enabled)
        true to if (enabled) on else off
    } catch (_: Exception) {
        false to read()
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
        check(read() == if (enabled) on else off)
    }
}
