package org.octopusgarage.meshtalk

import androidx.compose.runtime.*
import kotlinx.coroutines.*

// One pending transcription or review per take. The recorder owns the
// caption, which stays independent until the user accepts a proposal.
internal class TakeTranscript(private val engine: TakeTranscriber) {
    var text by mutableStateOf<String?>(null)
        private set
    var failed by mutableStateOf(false)
        private set
    private var work by mutableStateOf<Job?>(null)
    val busy get() = work != null

    fun start(scope: CoroutineScope, clip: VoiceClip, language: String, current: () -> Boolean) {
        if (busy || !scope.isActive || !current()) return
        clear()
        val task = scope.launch(start = CoroutineStart.LAZY) {
            try {
                val result = try {
                    engine.transcribe(clip, language)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    null
                } catch (_: LinkageError) {
                    null
                }
                if (isActive && work === coroutineContext.job && current()) {
                    text = result
                    failed = result == null
                }
            } finally {
                if (work === coroutineContext.job) work = null
            }
        }
        work = task
        task.start()
    }

    fun clear() {
        val pending = work
        work = null
        pending?.cancel()
        text = null
        failed = false
    }
}
