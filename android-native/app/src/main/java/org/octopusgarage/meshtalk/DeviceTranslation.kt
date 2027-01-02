package org.octopusgarage.meshtalk

import android.content.Context
import android.os.CancellationSignal
import android.view.translation.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.asExecutor
import kotlinx.coroutines.suspendCancellableCoroutine
import java.util.concurrent.atomic.AtomicReference
import kotlin.coroutines.resume

// Keep references to platform translation classes out of paths used on
// older versions. Query only after the user opens on-device translation.
@android.annotation.TargetApi(31)
internal object DeviceTranslation {
    private fun capabilities(context: Context): List<TranslationCapability> {
        val manager = context.getSystemService(TranslationManager::class.java) ?: return emptyList()
        val format = TranslationSpec.DATA_FORMAT_TEXT
        return manager.getOnDeviceTranslationCapabilities(format, format)
            .filter { it.state == TranslationCapability.STATE_ON_DEVICE }
    }

    private fun TranslationCapability.pair() =
        LanguagePair(sourceSpec.locale.toLanguageTag(), targetSpec.locale.toLanguageTag())

    fun languages(context: Context) = capabilities(context).map { it.pair() }.distinct()

    // Recheck after language selection. A model can be removed while the
    // dialog is open. Never initiate a download or a network fallback.
    suspend fun translate(context: Context, pair: LanguagePair, text: String): String? {
        val manager = context.getSystemService(TranslationManager::class.java) ?: return null
        val available = capabilities(context).firstOrNull { it.pair() == pair } ?: return null
        val direction = TranslationContext.Builder(available.sourceSpec, available.targetSpec).build()
        val request = TranslationRequest.Builder()
            .setFlags(TranslationRequest.FLAG_TRANSLATION_RESULT)
            .setTranslationRequestValues(listOf(TranslationRequestValue.forText(text))).build()
        val executor = Dispatchers.IO.asExecutor()
        return suspendCancellableCoroutine { pending ->
            val active = AtomicReference<Translator?>(null)
            val signal = CancellationSignal()
            fun release() {
                active.getAndSet(null)?.let { runCatching { it.destroy() } }
            }
            pending.invokeOnCancellation {
                executor.execute {
                    runCatching { signal.cancel() }
                    release()
                }
            }
            manager.createOnDeviceTranslator(direction, executor) { translator ->
                if (translator == null) {
                    pending.resume(null)
                    return@createOnDeviceTranslator
                }
                active.set(translator)
                if (!pending.isActive) {
                    release()
                    return@createOnDeviceTranslator
                }
                try {
                    translator.translate(request, signal, executor) { response ->
                        val value = response.translationResponseValues[0]
                        val result = if (response.translationStatus == TranslationResponse.TRANSLATION_STATUS_SUCCESS &&
                            value?.statusCode == TranslationResponseValue.STATUS_SUCCESS) value.text?.toString() else null
                        release()
                        if (pending.isActive) pending.resume(result)
                    }
                } catch (_: RuntimeException) {
                    release()
                    if (pending.isActive) pending.resume(null)
                }
            }
        }
    }
}
