package org.octopusgarage.meshtalk

import android.app.Application
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.junit.Assert.*
import org.junit.Test

class VoiceAudioTest {
    @Test fun invalidMediaFailsClosedAndCancelledPlaybackCannotPublishAnError() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as Application
        fun takes() = app.noBackupFilesDir.list().orEmpty().filter { it.startsWith("take-") }.toSet()
        val before = takes()
        val voice = VoiceAudio(app)
        // This test has no Activity or Compose recomposer. Wait for the
        // codec worker itself and then drain its final main-thread callback.
        fun awaitRelease() {
            for (worker in Thread.getAllStackTraces().keys.filter { it.name == "mesh-voice" }) {
                worker.join(30_000)
                assertFalse("Audio worker still running", worker.isAlive)
            }
            InstrumentationRegistry.getInstrumentation().waitForIdleSync()
            assertEquals(VoiceStage.Idle, voice.stage)
            assertEquals(before, takes())
        }
        val invalid = VoiceClip.recorded("0000ftypNoMedia".encodeToByteArray(), 1000)
        try {
            withContext(Dispatchers.Main) {
                voice.play(invalid)
                assertEquals(VoiceStage.Playing, voice.stage)
            }
            awaitRelease()
            withContext(Dispatchers.Main) {
                assertEquals(R.string.voice_play_error, voice.problem)
                voice.play(invalid)
                voice.clear()
                voice.permissionDenied()
                assertEquals(VoiceStage.Idle, voice.stage)
                assertNull(voice.take)
            }
            awaitRelease()
            assertEquals(R.string.voice_denied, voice.problem)
        } finally {
            withContext(Dispatchers.Main) { voice.clear() }
        }
    }
}
