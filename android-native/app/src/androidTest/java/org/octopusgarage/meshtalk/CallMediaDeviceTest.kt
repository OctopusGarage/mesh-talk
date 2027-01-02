package org.octopusgarage.meshtalk

import android.Manifest
import android.app.Application
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.ParcelFileDescriptor
import android.os.Process
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.webrtc.*
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

// Run only on an explicitly selected, isolated media fixture. Never request
// a camera or microphone permission as a side effect of the normal suite.
class CallMediaDeviceTest {
    @Test fun outgoingVideoAndIncomingAudioReleaseTheDeviceBetweenCalls() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("mediaFixture") == "isolated")
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val app = instrumentation.targetContext.applicationContext as Application
        for (permission in listOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.CAMERA)) {
            assertEquals(PackageManager.PERMISSION_GRANTED, app.checkSelfPermission(permission))
        }
        val activity = instrumentation.startActivitySync(
            Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        )
        try {
            exercise(app, outgoingVideo = true)
            exercise(app, outgoingVideo = false)
            checkDiagnostics()
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }

    // Inspect this instrumented process only. Never put matching lines in
    // the assertion or persist a copy of the device log.
    private fun checkDiagnostics() {
        val automation = InstrumentationRegistry.getInstrumentation().uiAutomation
        val output = automation.executeShellCommand("logcat -d --pid=${Process.myPid()} -b main")
        val forbidden = Regex("Set ICE ufrag|a=ice-(ufrag|pwd):|a=candidate:|a=fingerprint:", RegexOption.IGNORE_CASE)
        var observed = false
        var leaked = false
        ParcelFileDescriptor.AutoCloseInputStream(output).bufferedReader().useLines { lines ->
            for (line in lines) {
                if (line.contains("TestRunner")) observed = true
                if (forbidden.containsMatchIn(line)) leaked = true
            }
        }
        assertTrue("Instrumentation log unavailable", observed)
        assertFalse("WebRTC emitted private signaling in system logs", leaked)
    }

    private fun exercise(app: Application, outgoingVideo: Boolean) {
        val audio = checkNotNull(app.getSystemService(AudioManager::class.java))
        val mode = audio.mode
        val events = ArrayBlockingQueue<String>(8)
        val released = CountDownLatch(1)
        val outputs = ArrayBlockingQueue<CallRoutes>(16)
        val media = CallMedia(app, outgoingVideo, onLocal = { events.offer(it) },
            onConnected = { events.offer("connected") }, onFailure = { events.offer("failed $it") },
            onReleased = { released.countDown() }, onRoutes = { outputs.offer(it) })
        fun waitDescription(): String {
            val text = events.poll(45, TimeUnit.SECONDS)
            val status = text?.takeIf { it.startsWith("failed ") } ?: "timeout"
            assertTrue("Expected local ICE description ($status)", text?.startsWith("v=0") == true)
            assertTrue(text.contains("a=candidate:"))
            return text
        }
        try {
            // The first outgoing call initializes the process-wide SDK.
            val offer = if (outgoingVideo) {
                media.start(null)
                waitDescription()
            } else null
            Receiver().use { other ->
                if (offer != null) {
                    other.remote(SessionDescription.Type.OFFER, offer)
                    media.answer(other.description(offer = false))
                } else {
                    media.start(other.description(offer = true))
                    other.remote(SessionDescription.Type.ANSWER, waitDescription())
                }
                assertEquals("connected", events.poll(45, TimeUnit.SECONDS))
                assertTrue("Remote audio track", other.hasAudio)
                if (outgoingVideo) {
                    assertTrue("Remote decoded video", other.frame.await(30, TimeUnit.SECONDS))
                    media.camera(false)
                }
                if (android.os.Build.VERSION.SDK_INT >= 31) exerciseOutputs(media, outputs)
                media.microphone(false)
            }
        } finally {
            media.close()
            media.close()
            assertTrue("Native media release", released.await(30, TimeUnit.SECONDS))
            assertNull(media.context)
            assertEquals(mode, audio.mode)
        }
    }

    private fun exerciseOutputs(media: CallMedia, updates: ArrayBlockingQueue<CallRoutes>) {
        fun expect(predicate: (CallRoutes) -> Boolean): CallRoutes {
            val until = android.os.SystemClock.elapsedRealtime() + 35_000
            while (true) {
                val left = until - android.os.SystemClock.elapsedRealtime()
                val snapshot = updates.poll(left.coerceAtLeast(0), TimeUnit.MILLISECONDS)
                    ?: error("Expected an audio output change")
                if (predicate(snapshot)) return snapshot
            }
        }
        val speaker = android.media.AudioDeviceInfo.TYPE_BUILTIN_SPEAKER
        val initial = expect { routes -> routes.outputs.any { it.type == speaker } }
        val output = initial.outputs.first { it.type == speaker }
        media.selectOutput(output)
        expect { it.preferred == output && it.active == output && it.pending == null }
        media.selectOutput(output.copy(id = -1))
        expect { it.unavailable && it.pending == null }
        media.selectOutput(null)
        expect { !it.unavailable && it.pending == null && it.preferred == null }
        // Leave an active override for the owner's close path to release.
        media.selectOutput(output)
        expect { it.preferred == output && it.active == output }
    }

    // A second, receive-only endpoint on the same emulator uses a separate
    // connection and factory. No second microphone or Android focus owner.
    private class Receiver : PeerConnection.Observer, AutoCloseable {
        private val factory = PeerConnectionFactory.builder()
            .setVideoDecoderFactory(SoftwareVideoDecoderFactory()).createPeerConnectionFactory()
        private val complete = CountDownLatch(1)
        private val peer = checkNotNull(factory.createPeerConnection(
            PeerConnection.RTCConfiguration(emptyList()).apply { sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN },
            this,
        ))
        var hasAudio = false
        val frame = CountDownLatch(1)
        private val sink = VideoSink { frame.countDown() }
        private var video: VideoTrack? = null

        fun remote(type: SessionDescription.Type, sdp: String) {
            val result = Result()
            peer.setRemoteDescription(result, SessionDescription(type, sdp))
            result.await()
            val tracks = peer.receivers.mapNotNull { it.track() }
            hasAudio = tracks.any { it is AudioTrack }
            video = tracks.filterIsInstance<VideoTrack>().firstOrNull()
            video?.addSink(sink)
        }

        fun description(offer: Boolean): String {
            val created = Result()
            if (offer) {
                peer.addTransceiver(MediaStreamTrack.MediaType.MEDIA_TYPE_AUDIO,
                    RtpTransceiver.RtpTransceiverInit(RtpTransceiver.RtpTransceiverDirection.RECV_ONLY))
                peer.createOffer(created, MediaConstraints())
            } else peer.createAnswer(created, MediaConstraints())
            created.await()
            val applied = Result()
            peer.setLocalDescription(applied, checkNotNull(created.description))
            applied.await()
            assertTrue("Peer ICE gathering", complete.await(30, TimeUnit.SECONDS))
            return checkNotNull(peer.localDescription).description
        }

        override fun close() {
            video?.removeSink(sink)
            peer.dispose()
            factory.dispose()
        }

        override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) {
            if (state == PeerConnection.IceGatheringState.COMPLETE) complete.countDown()
        }
        override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) {}
        override fun onIceConnectionReceivingChange(receiving: Boolean) {}
        override fun onIceCandidate(candidate: IceCandidate) {}
        override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) {}
        override fun onSignalingChange(state: PeerConnection.SignalingState) {}
        override fun onAddStream(stream: MediaStream) {}
        override fun onRemoveStream(stream: MediaStream) {}
        override fun onRenegotiationNeeded() {}
        override fun onDataChannel(channel: DataChannel) {}

        private class Result : SdpObserver {
            private val ready = CountDownLatch(1)
            private var success = false
            var description: SessionDescription? = null
            override fun onCreateSuccess(value: SessionDescription) {
                description = value
                onSetSuccess()
            }
            override fun onSetSuccess() { success = true; ready.countDown() }
            override fun onCreateFailure(error: String) { ready.countDown() }
            override fun onSetFailure(error: String) { ready.countDown() }
            fun await() {
                assertTrue("Peer description callback", ready.await(30, TimeUnit.SECONDS))
                assertTrue("Peer description accepted", success)
            }
        }
    }
}
