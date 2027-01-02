package org.octopusgarage.meshtalk

import android.Manifest
import android.app.Application
import android.content.pm.PackageManager
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test

class TranscriptionDeviceTest {
    private val app get() = InstrumentationRegistry.getInstrumentation()
        .targetContext.applicationContext as Application

    @Test fun onlyTheCurrentTakeCanPublishEvenAfterCancellationOrRetry() = runBlocking {
        val clip = VoiceClip.recorded("0000ftypfake".toByteArray(), 3000)
        val release = CompletableDeferred<Unit>()
        var calls = 0
        var current = true
        val transcript = TakeTranscript(TakeTranscriber { audio, code ->
            assertSame(clip, audio)
            calls++
            if (code == "en") withContext(NonCancellable) { release.await() }
            if (code == "zh") null else "Test"
        })
        withContext(Dispatchers.Main.immediate) {
            transcript.start(this, clip, "en") { current }
            transcript.start(this, clip, "ja") { current }
            assertTrue(transcript.busy)
            assertEquals(1, calls)
            transcript.clear()
            assertFalse(transcript.busy)
            transcript.start(this, clip, "zh") { current }
            assertTrue(transcript.failed)
            transcript.start(this, clip, "auto") { current }
            assertEquals("Test", transcript.text)
            assertFalse(transcript.failed)
            transcript.clear()
            transcript.start(this, clip, "en") { current }
            current = false
            release.complete(Unit)
        }
        assertNull(transcript.text)
        assertFalse(transcript.failed)
        assertFalse(transcript.busy)
    }

    @Test fun malformedAudioKeepsTheTakeAndAllowsRetry() = runBlocking {
        val clip = VoiceClip.recorded("0000ftypinvalid".toByteArray(), 1000)
        val transcript = TakeTranscript(OfflineTranscriber(app))
        repeat(2) {
            withContext(Dispatchers.Main.immediate) {
                transcript.start(this, clip, "en") { true }
            }
            assertTrue(transcript.failed)
            assertNull(transcript.text)
            assertFalse(transcript.busy)
            assertEquals("0000ftypinvalid", clip.audio.decodeToString())
        }
    }

    @Test fun aCancelledLongTakeReleasesTheSameOfflineEngineForRetry() = runBlocking {
        assumeTrue(InstrumentationRegistry.getArguments().getString("speechFixture") == "long")
        assertEquals(PackageManager.PERMISSION_DENIED, app.checkSelfPermission(Manifest.permission.RECORD_AUDIO))
        val file = File(app.cacheDir, "synthetic-speech-test.m4a")
        require(file.length() in 1..VOICE_LIMIT.toLong())
        val clip = VoiceClip.recorded(file.readBytes(), 59_200)
        val engine = OfflineTranscriber(app)
        val first = async(start = CoroutineStart.UNDISPATCHED) { engine.transcribe(clip, "auto") }
        assertNull(engine.transcribe(clip, "en"))
        delay(1_000)
        first.cancelAndJoin()
        assertTrue(first.isCancelled)
        val text = checkNotNull(engine.transcribe(clip, "auto")).lowercase()
        assertTrue(text.contains("hello") && text.contains("morning"))
        assertTrue(text.length > 400)
        assertNull(voiceCaption(clip.audio, clip.mime))
    }

    // A host-created spoken sample only. Never scan chat, file or microphone input.
    @Test fun transcribesAnIsolatedRecordingWithoutMicrophonePermission() = runBlocking {
        assumeTrue(InstrumentationRegistry.getArguments().getString("speechFixture") == "synthetic")
        assertEquals(PackageManager.PERMISSION_DENIED, app.checkSelfPermission(Manifest.permission.RECORD_AUDIO))
        val file = File(app.cacheDir, "synthetic-speech-test.m4a")
        require(file.length() in 1..VOICE_LIMIT.toLong())
        val clip = VoiceClip.recorded(file.readBytes(), 5400)
        val samples = withContext(Dispatchers.Default) { decodeTake(clip) }
        assertTrue(samples.size in 80_000..90_000)
        assertTrue(samples.hasSignal())
        val engine = OfflineTranscriber(app)
        assertNull(engine.transcribe(clip, "unknown"))
        val text = checkNotNull(engine.transcribe(clip, "en")).lowercase()
        assertTrue(text.contains("hello") && text.contains("message") && text.contains("morning"))
        assertNull(voiceCaption(clip.audio, clip.mime))
        assertEquals(text, voiceCaption(clip.withCaption(text), clip.mime))
    }
}
