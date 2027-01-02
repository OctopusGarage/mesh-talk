package org.octopusgarage.meshtalk

import android.content.Context
import android.os.Build
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import uniffi.mesh_talk_mobile.googleTranslationPost
import uniffi.mesh_talk_mobile.googleTranslationText
import uniffi.mesh_talk_mobile.translationTargets
import java.net.URI
import javax.net.ssl.HttpsURLConnection

internal enum class TranslationMethod { Device, Google }

internal interface TranslationService {
    suspend fun languages(method: TranslationMethod): List<LanguagePair>
    suspend fun translate(input: TranslationSource, method: TranslationMethod, pair: LanguagePair): String?
}

internal class PhoneTranslationService(context: Context) : TranslationService {
    private val app = context.applicationContext

    override suspend fun languages(method: TranslationMethod): List<LanguagePair> = withContext(Dispatchers.IO) {
        when (method) {
            TranslationMethod.Google -> translationTargets().map { LanguagePair("auto", it) }
            TranslationMethod.Device -> if (Build.VERSION.SDK_INT >= 31) {
                try {
                    DeviceTranslation.languages(app)
                } catch (_: IllegalStateException) {
                    emptyList()
                } catch (_: SecurityException) {
                    emptyList()
                }
            } else emptyList()
        }
    }

    override suspend fun translate(
        input: TranslationSource, method: TranslationMethod, pair: LanguagePair,
    ): String? {
        if (!slot.tryLock()) return null
        return try {
            withTimeoutOrNull(15_000L) {
                if (!input.confirm()) return@withTimeoutOrNull null
                val reply = when (method) {
                    TranslationMethod.Google -> google(input, pair)
                    TranslationMethod.Device -> if (Build.VERSION.SDK_INT >= 31) withContext(Dispatchers.IO) {
                        DeviceTranslation.translate(app, pair, input.text)
                    } else null
                }
                validTranslation(reply, input.text)?.takeIf { input.confirm() }
            }
        } finally {
            slot.unlock()
        }
    }

    private suspend fun google(input: TranslationSource, pair: LanguagePair): String? = coroutineScope {
        val request = googleTranslationPost(input.text, pair.target)
        val connection = withContext(Dispatchers.IO) {
            URI(request.endpoint).toURL().openConnection() as HttpsURLConnection
        }
        val post = async(Dispatchers.IO) {
            val result = translationPost(connection, request.body, "application/x-www-form-urlencoded",
                authorize = { withContext(Dispatchers.Main.immediate) { input.confirm() } },
                active = { isActive }) ?: return@async null
            googleTranslationText(result, input.text)
        }
        try {
            post.await()
        } finally {
            if (!post.isCompleted) withContext(NonCancellable + Dispatchers.IO) {
                connection.disconnect()
            }
        }
    }

    private companion object {
        // A second dialog can never queue old content for a later request.
        val slot = Mutex()
    }
}
