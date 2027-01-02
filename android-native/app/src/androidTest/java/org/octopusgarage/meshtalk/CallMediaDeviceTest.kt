package org.octopusgarage.meshtalk

import android.Manifest
import android.app.Application
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import android.os.ParcelFileDescriptor
import android.os.Process
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.padding
import androidx.compose.ui.unit.dp
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.webrtc.*
import uniffi.mesh_talk_mobile.CallIceEndpoint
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
            val sites = readLocalFixture(app)
            val preview = InstrumentationRegistry.getArguments().getString("screenFixture") == "isolated"
            val capture = InstrumentationRegistry.getArguments().getString("projectionFixture") == "isolated"
            exercise(app, outgoingVideo = true, sites = sites,
                activity = if (preview || capture) activity as MainActivity else null, capture = capture)
            exerciseMeeting(app, sites)
            exercise(app, outgoingVideo = false)
            checkDiagnostics(sites.flatMap { it.urls + listOfNotNull(it.username, it.credential) })
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }

    // Optional, short-lived allocation on an isolated emulator host. Never
    // accept a remote service or credentials in instrumentation arguments.
    private fun readLocalFixture(app: Application): List<CallIceEndpoint> {
        if (InstrumentationRegistry.getArguments().getString("relayFixture") != "emulator") return emptyList()
        val file = java.io.File(app.cacheDir, "mt-ice-test")
        val rows = try {
            check(file.length() in 1L..1024L)
            file.readLines()
        } finally {
            check(file.delete())
        }
        check(rows.size == 3)
        val (url, user, secret) = rows
        val port = url.removePrefix("turn:10.0.2.2:").removeSuffix("?transport=udp").toIntOrNull()
        check(port != null && port in 1024..65535 && url == "turn:10.0.2.2:$port?transport=udp")
        check(user.length >= 8 && secret.length >= 16)
        return listOf(CallIceEndpoint(listOf(url), user, secret))
    }

    // Inspect this instrumented process only. Never put matching lines in
    // the assertion or persist a copy of the device log.
    private fun checkDiagnostics(privateValues: List<String>) {
        val automation = InstrumentationRegistry.getInstrumentation().uiAutomation
        val output = automation.executeShellCommand("logcat -d --pid=${Process.myPid()} -b main")
        val forbidden = Regex("Set ICE ufrag|a=ice-(ufrag|pwd):|a=candidate:|a=fingerprint:", RegexOption.IGNORE_CASE)
        var observed = false
        var leaked = false
        ParcelFileDescriptor.AutoCloseInputStream(output).bufferedReader().useLines { lines ->
            for (line in lines) {
                if (line.contains("TestRunner")) observed = true
                if (forbidden.containsMatchIn(line) || privateValues.any { it in line }) leaked = true
            }
        }
        assertTrue("Instrumentation log unavailable", observed)
        assertFalse("WebRTC emitted private signaling in system logs", leaked)
    }

    private fun exercise(
        app: Application, outgoingVideo: Boolean, sites: List<CallIceEndpoint> = emptyList(),
        activity: MainActivity? = null, capture: Boolean = false,
    ) {
        val audio = checkNotNull(app.getSystemService(AudioManager::class.java))
        val mode = audio.mode
        val events = ArrayBlockingQueue<String>(8)
        val released = CountDownLatch(1)
        val outputs = ArrayBlockingQueue<CallRoutes>(16)
        val boards = ArrayBlockingQueue<BoardState>(32)
        val media = CallMedia(app, outgoingVideo, onLocal = { events.offer(it) },
            onConnected = { events.offer("connected") }, onFailure = { events.offer("failed $it") },
            onReleased = { released.countDown() }, onRoutes = { outputs.offer(it) }, onBoard = { boards.offer(it) })
        fun waitDescription(): String {
            val text = events.poll(45, TimeUnit.SECONDS)
            val status = text?.takeIf { it.startsWith("failed ") } ?: "timeout"
            assertTrue("Expected local ICE description ($status)", text?.startsWith("v=0") == true)
            assertTrue(text.contains("a=candidate:"))
            if (sites.isNotEmpty()) {
                assertTrue("Expected a TURN allocation", text.lineSequence().any {
                    it.startsWith("a=candidate:") && it.contains(" typ relay")
                })
                for (site in sites) {
                    assertFalse("Unexpected issuer material in SDP", text.contains(checkNotNull(site.credential)))
                    assertFalse("Unexpected issuer identity in SDP", text.contains(checkNotNull(site.username)))
                }
            }
            return text
        }
        try {
            // The first outgoing call initializes the process-wide SDK.
            val offer = if (outgoingVideo) {
                media.start(null, sites, whiteboard = true)
                waitDescription()
            } else null
            val onlyRelay = InstrumentationRegistry.getArguments().getString("requireRelayedVideo") == "true"
            if (onlyRelay && outgoingVideo) check(sites.isNotEmpty())
            Receiver(if (onlyRelay) sites else emptyList(), outgoingVideo).use { other ->
                if (offer != null) {
                    other.remote(SessionDescription.Type.OFFER, offer)
                    media.answer(other.description(offer = false), whiteboard = true)
                } else {
                    media.start(other.description(offer = true))
                    other.remote(SessionDescription.Type.ANSWER, waitDescription())
                }
                assertEquals("connected", events.poll(45, TimeUnit.SECONDS))
                assertTrue("Remote audio track", other.hasAudio)
                if (outgoingVideo) {
                    assertTrue("Remote decoded video", other.frame.await(30, TimeUnit.SECONDS))
                    if (capture) exerciseCapture(checkNotNull(activity), media, other)
                    else if (activity != null) exercisePresentation(activity, media, other)
                    media.camera(false)
                    checkNotNull(other.board).exchange(media, boards)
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

    private fun exerciseMeeting(app: Application, sites: List<CallIceEndpoint>) {
        val mode = checkNotNull(app.getSystemService(AudioManager::class.java)).mode
        val released = CountDownLatch(1)
        val failures = ArrayBlockingQueue<String>(8)
        val media = CallMedia(app, false, {}, {}, { failures.offer("focus") }, { released.countDown() })
        val remotes = mutableListOf<Receiver>()
        try {
            fun requireRoomAudio() {
                // The local callback can precede the last receiver's DTLS
                // transition. Check each end and require concurrent connections.
                remotes.forEach { it.awaitAudio() }
                assertEquals(3, remotes.count { it.connected() })
                assertTrue(failures.isEmpty())
            }
            media.startMeeting()
            for (index in 0..3) {
                if (index == 3) {
                    requireRoomAudio()
                    media.dropVoice(1)
                    remotes.removeAt(1).close()
                    media.microphone(false)
                }
                val local = ArrayBlockingQueue<String>(1)
                val ready = CountDownLatch(1)
                val other = Receiver(if (sites.isEmpty()) emptyList() else sites, false)
                remotes.add(other)
                val offer = if (index == 1) other.description(true) else null
                media.voice(index, offer, sites, { local.offer(it) },
                    { ready.countDown() }, { failures.offer("peer $index") })
                val sdp = checkNotNull(local.poll(35, TimeUnit.SECONDS)) { "Missing group SDP" }
                assertEquals(1, sdp.lineSequence().count { it.startsWith("m=") })
                assertTrue(sdp.contains("m=audio "))
                if (offer == null) {
                    other.remote(SessionDescription.Type.OFFER, sdp)
                    media.voiceAnswer(index, other.description(false))
                } else {
                    other.remote(SessionDescription.Type.ANSWER, sdp)
                }
                assertTrue("Group audio did not connect", ready.await(35, TimeUnit.SECONDS))
                assertTrue(other.hasAudio)
                assertTrue(failures.isEmpty())
            }
            media.microphone(true)
            requireRoomAudio()
        } finally {
            media.close()
            remotes.forEach { it.close() }
            assertTrue(released.await(30, TimeUnit.SECONDS))
            assertEquals(mode, checkNotNull(app.getSystemService(AudioManager::class.java)).mode)
        }
    }

    // Opt in only on an empty test device. An operator uses the real system
    // picker, cancels once, then shares and stops. The test never grants
    // projection access, records pixels or retains the permission intent.
    private fun exerciseCapture(activity: MainActivity, media: CallMedia, remote: Receiver) {
        val runner = InstrumentationRegistry.getInstrumentation()
        val sharing = checkNotNull(media.sharing)
        val phases = ArrayBlockingQueue<CapturePhase>(24)
        val output = CountDownLatch(1)
        val returned = CountDownLatch(1)
        val sink = VideoSink { frame ->
            val ratio = maxOf(frame.rotatedWidth, frame.rotatedHeight).toDouble() /
                minOf(frame.rotatedWidth, frame.rotatedHeight)
            if (ratio > 1.6) output.countDown()
            else if (output.count == 0L && ratio in 1.25..1.42) returned.countDown()
        }
        remote.renderTo(sink)
        try {
            runner.runOnMainSync {
                activity.setContent {
                    androidx.compose.material3.MaterialTheme {
                        androidx.compose.runtime.CompositionLocalProvider(LocalPermissionTransition provides activity.prompt) {
                            val phase = sharing.phase
                            androidx.compose.runtime.LaunchedEffect(phase) { phases.offer(phase) }
                            androidx.compose.foundation.layout.Column(
                                androidx.compose.ui.Modifier.padding(32.dp),
                            ) {
                                CaptureControls(sharing, camera = true)
                            }
                        }
                    }
                }
            }
            fun expect(expected: CapturePhase) {
                val until = android.os.SystemClock.elapsedRealtime() + 120_000
                while (true) {
                    val left = (until - android.os.SystemClock.elapsedRealtime()).coerceAtLeast(0L)
                    val next = phases.poll(left, TimeUnit.MILLISECONDS) ?: error("Missing transition to $expected")
                    if (next == expected) return
                    if (next == CapturePhase.Off && expected == CapturePhase.Live) error("Capture failed to start")
                }
            }
            expect(CapturePhase.Off)
            expect(CapturePhase.Asking)
            expect(CapturePhase.Off)
            assertFalse(sharing.failed)
            assertEquals(1L, output.count)
            expect(CapturePhase.Asking)
            expect(CapturePhase.Live)
            assertTrue("Remote presentation shape", output.await(40, TimeUnit.SECONDS))
            expect(CapturePhase.Off)
            assertFalse(sharing.failed)
            assertNull((activity.application as MeshTalkApplication).screenShare)
            assertTrue("Camera returned after sharing", returned.await(40, TimeUnit.SECONDS))
        } finally {
            remote.stopRendering(sink)
            runner.runOnMainSync { activity.setContent {} }
        }
    }

    private fun exercisePresentation(activity: MainActivity, media: CallMedia, remote: Receiver) {
        val runner = InstrumentationRegistry.getInstrumentation()
        val automation = runner.uiAutomation
        val graphics = checkNotNull(media.context)
        val restored = CountDownLatch(1)
        val state = androidx.compose.runtime.mutableStateOf(true)
        val live = CallView("presentation", "peer", "Synthetic device", true, CallPhase.Live)
        remote.renderTo(media.incoming)
        try {
            runner.runOnMainSync {
                activity.setContent {
                    androidx.compose.material3.MaterialTheme {
                        if (state.value) Presentation(live, media, graphics) {
                            state.value = false
                            restored.countDown()
                        }
                    }
                }
            }
            fun click(label: Int) {
                val title = activity.getString(label)
                var status = "missing"
                val until = android.os.SystemClock.elapsedRealtime() + 20_000
                do {
                    if (android.os.Build.VERSION.SDK_INT >= 34) automation.clearCache()
                    val root = automation.rootInActiveWindow
                    if (root != null && root.packageName?.toString() == activity.packageName) {
                        // Compose can expose a button and its text on separate virtual nodes.
                        val nodes = mutableListOf(root)
                        var index = 0
                        while (index < nodes.size && index < 128) {
                            val node = nodes[index++]
                            repeat(node.childCount) { n -> node.getChild(n)?.let(nodes::add) }
                            if (node.text?.toString() != title) continue
                            var target = node
                            while (!target.isClickable) target = target.parent ?: break
                            status = "visible=${target.isVisibleToUser}, enabled=${target.isEnabled}, action=${target.isClickable}"
                            if (target.isVisibleToUser && target.isEnabled && target.isClickable &&
                                target.performAction(android.view.accessibility.AccessibilityNodeInfo.ACTION_CLICK)) return
                        }
                    }
                    android.os.SystemClock.sleep(100)
                } while (android.os.SystemClock.elapsedRealtime() < until)
                fail("Presentation control unavailable: $title ($status)")
            }
            click(R.string.call_actual)
            click(R.string.call_fit)
            click(R.string.call_restore)
            assertTrue(restored.await(20, TimeUnit.SECONDS))
        } finally {
            remote.stopRendering(media.incoming)
            runner.runOnMainSync { state.value = false }
            runner.waitForIdleSync()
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
    // The remote endpoint speaks the desktop wire format directly.
    internal class DesktopBoard(peer: PeerConnection) : DataChannel.Observer, AutoCloseable {
        private val channel = checkNotNull(peer.createDataChannel("mesh-talk.whiteboard.v1", DataChannel.Init().apply {
            id = 2
            ordered = true
            negotiated = true
        }))
        private val frames = ArrayBlockingQueue<String>(12)
        init { channel.registerObserver(this) }

        override fun onBufferedAmountChange(previousAmount: Long) {}
        override fun onStateChange() {}
        override fun onMessage(buffer: DataChannel.Buffer) {
            if (buffer.binary || buffer.data.remaining() !in 1..16384) return
            val data = ByteArray(buffer.data.remaining())
            buffer.data.get(data)
            frames.offer(data.decodeToString())
        }
        private fun expect(kind: String) {
            val next = frames.poll(30, TimeUnit.SECONDS)
            assertTrue("Missing whiteboard frame", next?.contains("\"kind\":\"$kind\"") == true)
        }
        private fun reply(data: String) {
            assertTrue(channel.send(DataChannel.Buffer(java.nio.ByteBuffer.wrap(data.encodeToByteArray()), false)))
        }

        fun exchange(media: CallMedia, updates: ArrayBlockingQueue<BoardState>) {
            fun awaitPhase(phase: BoardPhase, count: Int = 0) {
                val until = android.os.SystemClock.elapsedRealtime() + 30_000
                while (true) {
                    val left = (until - android.os.SystemClock.elapsedRealtime()).coerceAtLeast(0L)
                    val next = updates.poll(left, TimeUnit.MILLISECONDS) ?: error("Board transition missing")
                    if (next.phase == phase && next.marks.size == count) return
                }
            }
            expect("hello")
            reply("""{"kind":"hello","board":null}""")
            awaitPhase(BoardPhase.Ready)
            media.boardAction { invite("drawing-17") }
            expect("invite")
            reply("""{"kind":"accept","board":"drawing-17"}""")
            awaitPhase(BoardPhase.Active)
            media.boardAction {
                commit(BoardDrawing("pen", "#0088cc", 4.0, listOf(BoardPoint(3.0, 7.5))))
            }
            expect("add")
            reply("""{"kind":"add","board":"drawing-17","order":2,"drawing":{"kind":"text","text":"蓝","width":3,"points":[{"x":22,"y":30}],"color":"#123456"}}""")
            awaitPhase(BoardPhase.Active, 2)
            media.boardAction { undo() }
            expect("undo")
            awaitPhase(BoardPhase.Active, 1)
            reply("""{"kind":"end","board":"drawing-17"}""")
            expect("end-ack")
            awaitPhase(BoardPhase.Ended, 1)
        }

        override fun close() {
            channel.unregisterObserver()
            channel.close()
            channel.dispose()
        }
    }

    internal class Receiver(private val relays: List<CallIceEndpoint>, whiteboard: Boolean) : PeerConnection.Observer, AutoCloseable {
        private val factory = PeerConnectionFactory.builder()
            .setVideoDecoderFactory(SoftwareVideoDecoderFactory()).createPeerConnectionFactory()
        private val complete = CountDownLatch(1)
        private val peer = checkNotNull(factory.createPeerConnection(
            PeerConnection.RTCConfiguration(relays.map { site ->
                PeerConnection.IceServer.builder(site.urls)
                    .setUsername(checkNotNull(site.username)).setPassword(checkNotNull(site.credential)).createIceServer()
            }).apply {
                sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
                if (relays.isNotEmpty()) iceTransportsType = PeerConnection.IceTransportsType.RELAY
            },
            this,
        ))
        val board = if (whiteboard) DesktopBoard(peer) else null
        var hasAudio = false
        val frame = CountDownLatch(1)
        private val sink = VideoSink { frame.countDown() }
        private var video: VideoTrack? = null

        // A negotiated track can exist on a completely silent network.
        // Require both new RTP packets and advancing decoded audio samples.
        fun awaitAudio() {
            fun progress(): Pair<Long, Long> {
                val measured = ArrayBlockingQueue<Pair<Long, Long>>(1)
                peer.getStats { report ->
                    val audio = report.statsMap.values.firstOrNull {
                        it.type == "inbound-rtp" && it.members["kind"] == "audio"
                    }?.members
                    fun count(field: String) = (audio?.get(field) as? Number)?.toLong() ?: 0L
                    measured.offer(count("packetsReceived") to count("totalSamplesReceived"))
                }
                return checkNotNull(measured.poll(5, TimeUnit.SECONDS)) { "Missing receiver statistics" }
            }
            val baseline = progress()
            val until = android.os.SystemClock.elapsedRealtime() + 15_000L
            do {
                Thread.sleep(150)
                val now = progress()
                if (connected() && now.first > baseline.first && now.second > baseline.second) return
            } while (android.os.SystemClock.elapsedRealtime() < until)
            fail("Expected connected receiver with advancing packets and samples, state=${peer.connectionState()}")
        }

        fun connected() = peer.connectionState() == PeerConnection.PeerConnectionState.CONNECTED
        fun renderTo(output: VideoSink) = checkNotNull(video).addSink(output)
        fun stopRendering(output: VideoSink) = checkNotNull(video).removeSink(output)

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
            val local = checkNotNull(peer.localDescription).description
            if (relays.isNotEmpty()) {
                val candidates = local.lineSequence().filter { it.startsWith("a=candidate:") }
                assertTrue("Receiver needs exclusively relay candidates",
                    candidates.any() && candidates.all { it.contains(" typ relay ") || it.endsWith(" typ relay") })
            }
            return local
        }

        override fun close() {
            board?.close()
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
