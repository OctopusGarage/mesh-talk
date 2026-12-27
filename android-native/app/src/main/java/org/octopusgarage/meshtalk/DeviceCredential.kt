package org.octopusgarage.meshtalk

import java.io.DataInputStream
import java.io.File
import java.nio.ByteBuffer
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.MessageDigest
import javax.crypto.Cipher
import uniffi.mesh_talk_mobile.DeviceUnlockBinding

// Deliberately no generated toString, copy or saved-state representation.
internal class DevicePassword(val binding: DeviceUnlockBinding, val password: String)

// One bounded, authenticated file per explicit opt-in. Only the Android host
// sees it. A slot is neither a user index nor authority to select a profile.
internal object DeviceCredential {
    private const val VERSION: Byte = 1
    private const val IV_SIZE = 12
    private const val HEADER = 1 + IV_SIZE
    private const val LIMIT = 8192
    private const val DIRECTORY = "device-unlock"
    private const val PREFIX = "org.octopusgarage.meshtalk.unlock.v1."

    fun slot(alias: String): String {
        require(alias.isNotBlank() && alias.length <= 128)
        val digest = MessageDigest.getInstance("SHA-256").digest(alias.encodeToByteArray())
        return PREFIX + digest.joinToString("") { (it.toInt() and 255).toString(16).padStart(2, '0') }
    }

    fun file(root: File, slot: String) = File(File(root, DIRECTORY), "$slot.bin")

    fun configured(root: File) = File(root, DIRECTORY).list()?.any {
        it.startsWith(PREFIX) && it.endsWith(".bin")
    } == true

    fun read(file: File): ByteArray {
        val count = file.length()
        require(count in (HEADER + 16L)..LIMIT.toLong())
        return DataInputStream(file.inputStream()).use { input ->
            ByteArray(count.toInt()).also {
                input.readFully(it)
                require(input.read() == -1)
            }
        }
    }

    fun publish(file: File, bytes: ByteArray, admit: () -> Unit) {
        iv(bytes)
        val dir = Files.createDirectories(file.toPath().parent)
        val staged = Files.createTempFile(dir, ".pending-", null)
        try {
            Files.write(staged, bytes)
            admit()
            Files.move(staged, file.toPath(), StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING)
        } finally {
            Files.deleteIfExists(staged)
        }
    }

    fun iv(bytes: ByteArray): ByteArray {
        require(bytes.size in (HEADER + 16)..LIMIT && bytes[0] == VERSION)
        return bytes.copyOfRange(1, HEADER)
    }

    fun seal(slot: String, cipher: Cipher, binding: DeviceUnlockBinding, password: String): ByteArray {
        val iv = cipher.iv
        require(iv.size == IV_SIZE)
        val account = binding.accountId.encodeToByteArray()
        val device = binding.deviceId.encodeToByteArray()
        require(account.size in 1..128 && device.size in 1..128)
        val secret = password.encodeToByteArray()
        try {
            require(secret.size in 1..1024)
            val clear = ByteBuffer.allocate(16 + account.size + device.size + secret.size)
            try {
                clear.putInt(account.size).put(account).putInt(device.size).put(device)
                    .putLong(binding.revision.toLong()).put(secret)
                cipher.updateAAD(slot.encodeToByteArray())
                return byteArrayOf(VERSION) + iv + cipher.doFinal(clear.array())
            } finally {
                clear.array().fill(0)
            }
        } finally {
            secret.fill(0)
        }
    }

    fun open(slot: String, cipher: Cipher, bytes: ByteArray): DevicePassword {
        require(iv(bytes).contentEquals(cipher.iv))
        cipher.updateAAD(slot.encodeToByteArray())
        val clear = cipher.doFinal(bytes, HEADER, bytes.size - HEADER)
        try {
            val input = ByteBuffer.wrap(clear)
            fun id(): String {
                val length = input.int
                require(length in 1..128)
                return ByteArray(length).also { input.get(it) }.decodeToString(throwOnInvalidSequence = true)
            }
            val binding = DeviceUnlockBinding(id(), id(), input.long.toULong())
            require(input.remaining() in 1..1024)
            return DevicePassword(binding, clear.decodeToString(input.position(), throwOnInvalidSequence = true))
        } finally {
            clear.fill(0)
        }
    }
}
