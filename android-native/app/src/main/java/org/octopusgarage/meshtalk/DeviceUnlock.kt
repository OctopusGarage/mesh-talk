package org.octopusgarage.meshtalk

import android.content.Context
import android.hardware.biometrics.BiometricManager
import android.hardware.biometrics.BiometricPrompt
import android.os.CancellationSignal
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import androidx.annotation.RequiresApi
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.coroutines.resume
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.DeviceUnlockBinding

// Biometric authentication is scoped to one Keystore operation. The host never
// receives a reusable "authenticated" flag and cannot authorize an account.
@RequiresApi(30)
internal object DeviceUnlock {
    private const val STORE = "AndroidKeyStore"
    private const val STRONG = BiometricManager.Authenticators.BIOMETRIC_STRONG

    private fun keys() = KeyStore.getInstance(STORE).apply { load(null) }

    fun available(context: Context) = context.getSystemService(BiometricManager::class.java)
        ?.canAuthenticate(STRONG) == BiometricManager.BIOMETRIC_SUCCESS

    private fun create(slot: String): SecretKey {
        val spec = KeyGenParameterSpec.Builder(
            slot, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        ).setKeySize(256)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setUserAuthenticationRequired(true)
            .setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
            .setInvalidatedByBiometricEnrollment(true)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, STORE).apply {
            init(spec)
        }.generateKey()
    }

    private suspend fun authorize(context: Context, cipher: Cipher, title: Int): Cipher? =
        suspendCancellableCoroutine { result ->
            val signal = CancellationSignal()
            result.invokeOnCancellation { signal.cancel() }
            val executor = context.mainExecutor
            val prompt = BiometricPrompt.Builder(context)
                .setTitle(context.getString(title))
                .setAllowedAuthenticators(STRONG)
                .setNegativeButton(context.getString(R.string.cancel), executor) { _, _ ->
                    if (result.isActive) result.resume(null)
                }.build()
            if (result.isActive) prompt.authenticate(
                BiometricPrompt.CryptoObject(cipher), signal, executor,
                object : BiometricPrompt.AuthenticationCallback() {
                    override fun onAuthenticationSucceeded(auth: BiometricPrompt.AuthenticationResult) {
                        if (result.isActive) result.resume(auth.cryptoObject?.cipher?.takeIf { it === cipher })
                    }

                    override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                        if (!result.isActive) return
                        if (errorCode == BiometricPrompt.BIOMETRIC_ERROR_USER_CANCELED ||
                            errorCode == BiometricPrompt.BIOMETRIC_ERROR_CANCELED) {
                            result.resume(null)
                        } else {
                            result.resumeWith(Result.failure(IllegalStateException()))
                        }
                    }
                },
            )
        }

    suspend fun enable(
        context: Context,
        alias: String,
        binding: DeviceUnlockBinding,
        password: String,
        io: CoroutineDispatcher,
        admit: () -> Unit,
    ): Boolean {
        val slot = DeviceCredential.slot(alias)
        val file = withContext(io) { DeviceCredential.file(context.noBackupFilesDir, slot) }
        var created = false
        try {
            val cipher = withContext(io) {
                check(!file.exists() && available(context))
                val key = create(slot)
                created = true
                Cipher.getInstance("AES/GCM/NoPadding").apply { init(Cipher.ENCRYPT_MODE, key) }
            }
            val authorized = authorize(context, cipher, R.string.biometric_enable) ?: return false
            withContext(io) {
                val bytes = DeviceCredential.seal(slot, authorized, binding, password)
                DeviceCredential.publish(file, bytes) {
                    ensureActive()
                    admit()
                    ensureActive()
                }
            }
            return true
        } finally {
            if (created) withContext(io + NonCancellable) {
                if (!file.exists()) keys().deleteEntry(slot)
            }
        }
    }

    // Delete the key first. A failed file deletion cannot leave a usable login.
    fun forget(context: Context, alias: String) {
        val slot = DeviceCredential.slot(alias)
        keys().deleteEntry(slot)
        val file = DeviceCredential.file(context.noBackupFilesDir, slot)
        check(!file.exists() || file.delete())
    }

    suspend fun read(context: Context, alias: String): DevicePassword? {
        val slot = DeviceCredential.slot(alias)
        val (bytes, cipher) = withContext(Dispatchers.IO) {
            val data = DeviceCredential.read(DeviceCredential.file(context.noBackupFilesDir, slot))
            val key = checkNotNull(keys().getKey(slot, null) as? SecretKey)
            data to Cipher.getInstance("AES/GCM/NoPadding").apply {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, DeviceCredential.iv(data)))
            }
        }
        val authorized = authorize(context, cipher, R.string.biometric_unlock) ?: return null
        return withContext(Dispatchers.IO) { DeviceCredential.open(slot, authorized, bytes) }
    }
}
