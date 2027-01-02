package org.octopusgarage.meshtalk

import android.app.ActivityManager
import android.app.Application
import android.content.res.AssetManager
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Mutex
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.resume

internal val speechLanguages = listOf("auto", "zh", "en", "ja", "ko", "es", "pt", "fr", "de", "it")

internal fun interface TakeTranscriber {
    suspend fun transcribe(take: VoiceClip, language: String): String?
}

internal class OfflineTranscriber(private val app: Application) : TakeTranscriber {
    override suspend fun transcribe(take: VoiceClip, language: String): String? {
        if (language !in speechLanguages || !slot.tryLock()) return null
        return try {
            withTimeoutOrNull(90_000L) {
                withContext(Dispatchers.Default) {
                    val memory = ActivityManager.MemoryInfo()
                    val manager = app.getSystemService(ActivityManager::class.java) ?: return@withContext null
                    manager.getMemoryInfo(memory)
                    if (memory.lowMemory || memory.availMem - memory.threshold < 256L * 1024 * 1024) {
                        return@withContext null
                    }
                    val samples = decodeTake(take)
                    if (!samples.hasSignal()) return@withContext null
                    ensureActive()
                    SpeechEngine.run(app.assets, samples, language)
                }
            }
        } finally {
            slot.unlock()
        }
    }

    private companion object {
        // Never queue the previous account's audio or load two models.
        val slot = Mutex()
    }
}

private object SpeechEngine {
    private val next = AtomicLong()
    init { System.loadLibrary("mesh_speech") }

    private external fun cancel(ticket: Long)
    private external fun recognize(
        assets: AssetManager, ticket: Long, audio: FloatArray, count: Int, language: String,
    ): ByteArray?

    suspend fun run(assets: AssetManager, samples: SpeechSamples, language: String): String? =
        suspendCancellableCoroutine { result ->
            val id = next.incrementAndGet()
            result.invokeOnCancellation { cancel(id) }
            if (result.isActive) {
                val bytes = recognize(assets, id, samples.audio, samples.size, language)
                result.resume(bytes?.let(::speechResult))
            }
        }
}
