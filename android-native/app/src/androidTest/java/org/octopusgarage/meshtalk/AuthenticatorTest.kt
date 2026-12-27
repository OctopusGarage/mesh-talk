package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession

class AuthenticatorTest {
    // Use the same manual key a separate authenticator sees. Do not read
    // Rust internals or persist this synthetic enrollment outside the fixture.
    private fun currentCode(seed: String): String {
        check(seed.length == 32)
        val bits = seed.map { "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567".indexOf(it) }
        check(bits.all { it >= 0 })
        val secret = ByteArray(20) { offset ->
            var value = 0
            for (index in offset * 8 until offset * 8 + 8) {
                val next = (bits[index / 5] shr (4 - index % 5)) and 1
                value = (value shl 1) or next
            }
            value.toByte()
        }
        val step = System.currentTimeMillis() / 30_000
        val tag = Mac.getInstance("HmacSHA1").run {
            init(SecretKeySpec(secret, "HmacSHA1"))
            doFinal(ByteArray(8) { (step ushr (56 - 8 * it)).toByte() })
        }
        val start = tag.last().toInt() and 15
        var value = 0
        for (i in start until start + 4) value = (value shl 8) or (tag[i].toInt() and 255)
        return ((value and Int.MAX_VALUE) % 1_000_000).toString().padStart(6, '0')
    }

    @Test fun setupCancelEnableAndRecoverUsingThePublicAndroidBinding() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "authenticator-").toFile()
        val password = UUID.randomUUID().toString()
        try {
            val codes = MobileSession.register(root.absolutePath, "alice", password, "Alice").use { phone ->
                val id = phone.identity().accountId
                phone.securityEditor(id).use { editor ->
                    phone.beginAuthenticator(editor, password)
                    editor.cancel()
                    assertTrue(editor.isClosed())
                    assertFalse(phone.securityStatus().enabled)
                }
                phone.securityEditor(id).use { editor ->
                    val setup = phone.beginAuthenticator(editor, password)
                    val page = SecurityView(phone.identity(), phone.securityStatus(), setup)
                    assertFalse(page.canConfirm("123456", false))
                    assertFalse(page.canConfirm("12345", true))
                    assertFalse(page.copy(busy = true).canConfirm("123456", true))
                    val proof = currentCode(setup.manualSeed)
                    assertTrue(page.canConfirm(proof, true))
                    val result = phone.confirmAuthenticator(editor, proof)
                    assertTrue(result.enabled)
                    assertEquals(10u, result.recoveryRemaining)
                    assertFalse(result.syncPending)
                    phone.lock()
                    setup.recoveryCodes
                }
            }
            assertThrows(MobileException.SecondFactor::class.java) {
                MobileSession.signIn(root.absolutePath, "alice", password, null).close()
            }
            MobileSession.signIn(root.absolutePath, "alice", password, codes[0]).use { phone ->
                assertEquals(9u, phone.securityStatus().recoveryRemaining)
                phone.securityEditor(phone.identity().accountId).use { editor ->
                    val result = phone.disableAuthenticator(editor, password, codes[1])
                    assertFalse(result.enabled)
                }
                phone.lock()
            }
            MobileSession.signIn(root.absolutePath, "alice", password, null).use { phone ->
                assertFalse(phone.securityStatus().enabled)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
