package org.octopusgarage.meshtalk

import android.app.Application
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.*
import org.webrtc.*
import uniffi.mesh_talk_mobile.CallIceEndpoint
import uniffi.mesh_talk_mobile.MobileConference

internal class CallVideo : VideoSink {
    private var output: VideoSink? = null

    @Synchronized fun attach(renderer: VideoSink) { output = renderer }
    @Synchronized fun detach(renderer: VideoSink) { if (output === renderer) output = null }
    @Synchronized override fun onFrame(frame: VideoFrame) { output?.onFrame(frame) }
}

internal enum class CallFault { Connection, Camera, Audio }

// All SDK creation, callbacks that touch a peer, and teardown share one
// serial lane. This also orders two successive owners of the microphone.
internal class CallMedia(
    private val app: Application,
    private val video: Boolean,
    private val onLocal: (String) -> Unit,
    private val onConnected: () -> Unit,
    private val onFailure: (CallFault) -> Unit,
    private val onReleased: () -> Unit = {},
    private val onRoutes: (CallRoutes) -> Unit = {},
    private val onBoard: (BoardState) -> Unit = {},
    private val onCameraPaused: () -> Unit = {},
) {
    private val main = Handler(Looper.getMainLooper())
    private val closed = AtomicBoolean()
    private var conference: ConferenceAudio? = null
    private var direct: CallPeer? = null
    private val voices = mutableMapOf<Any, CallPeer>()
    private var boardChannel: CallBoardChannel? = null
    @Volatile var offersBoard = false
        private set
    private var factory: PeerConnectionFactory? = null
    private var graphics: EglBase? = null
    private var capturer: CameraVideoCapturer? = null
    private var helper: SurfaceTextureHelper? = null
    private var videoSource: VideoSource? = null
    private var cameraTrack: VideoTrack? = null
    private var videoSender: RtpSender? = null
    private var presentation: ScreenFeed? = null
    val sharing = if (video && Build.VERSION.SDK_INT >= 34 && app is MeshTalkApplication)
        ScreenSharing(app, this) else null
    private var micSource: AudioSource? = null
    private var mic: AudioTrack? = null
    private var remote: VideoTrack? = null
    private var stage = CallFault.Connection
    private var focus: AudioFocusRequest? = null
    private var previousMode: Int? = null
    private var routes: CommunicationRoutes? = null
    private var previousSpeaker = false
    private var speakerSelected = false
    private val audio = checkNotNull(app.getSystemService(AudioManager::class.java))
    @Volatile var context: EglBase.Context? = null
        private set
    val incoming = CallVideo()
    val outgoing = CallVideo()

    private fun post(action: () -> Unit) {
        main.post { if (!closed.get()) action() }
    }

    private fun fail(fault: CallFault = CallFault.Connection) = post { onFailure(fault) }

    private fun execute(action: () -> Unit) {
        if (closed.get()) return
        worker.launch {
            if (closed.get()) return@launch
            try {
                action()
            } catch (_: Exception) {
                fail(stage)
            } catch (_: LinkageError) {
                fail(stage)
            }
        }
    }

    private fun prepare() {
        check(factory == null)
        if (!initialized) {
            PeerConnectionFactory.initialize(
                PeerConnectionFactory.InitializationOptions.builder(app)
                    .createInitializationOptions(),
            )
            Logging.enableLogToDebugOutput(Logging.Severity.LS_NONE)
            initialized = true
        }
        stage = CallFault.Audio
        takeFocus()
        stage = CallFault.Connection
        val options = PeerConnectionFactory.Options().apply {
            networkIgnoreMask = PeerConnectionFactory.Options.ADAPTER_TYPE_CELLULAR or
                PeerConnectionFactory.Options.ADAPTER_TYPE_VPN or PeerConnectionFactory.Options.ADAPTER_TYPE_LOOPBACK
        }
        val builder = PeerConnectionFactory.builder().setOptions(options)
        if (video) {
            val egl = EglBase.create()
            graphics = egl
            context = egl.eglBaseContext
            builder.setVideoEncoderFactory(DefaultVideoEncoderFactory(context, false, true))
                .setVideoDecoderFactory(DefaultVideoDecoderFactory(context))
        }
        if (closed.get()) return
        val owner = builder.createPeerConnectionFactory()
        factory = owner
        val source = owner.createAudioSource(MediaConstraints())
        micSource = source
        mic = owner.createAudioTrack("microphone", source)
    }

    fun start(
        offer: String?, sites: List<CallIceEndpoint> = emptyList(), whiteboard: Boolean = false,
    ) = execute {
        prepare()
        if (closed.get()) return@execute
        val owner = checkNotNull(factory)
        val connection = CallPeer(worker, ::post, onLocal, onConnected, { fail() }) { peer ->
            if (video) {
                remote = peer.receivers.mapNotNull { it.track() as? VideoTrack }.firstOrNull()
                remote?.addSink(incoming)
            }
        }
        direct = connection
        connection.start(owner, checkNotNull(mic), sites, offer) { peer ->
            if (whiteboard) {
                boardChannel = CallBoardChannel.open(peer, offer == null, worker, main) {
                    if (!closed.get() && offersBoard) onBoard(it)
                }
                offersBoard = boardChannel != null
            }
            if (video && !closed.get()) {
                stage = CallFault.Camera
                addCamera(owner, peer)
                stage = CallFault.Connection
            }
        }
    }

    fun startConference(room: MobileConference, audible: (ULong, Set<String>) -> Unit) = execute {
        check(factory == null && conference == null && !video)
        stage = CallFault.Audio
        takeFocus()
        conference = ConferenceAudio(app, worker, room, { revision, ids -> post { audible(revision, ids) } }, { fail(CallFault.Audio) })
    }

    fun conferenceActive(revision: ULong, enabled: Boolean) = execute {
        val audio = checkNotNull(conference)
        audio.revision = revision
        if (enabled) audio.start() else audio.stop()
    }

    fun startMeeting() = execute {
        check(!video)
        prepare()
    }

    fun voice(
        key: Any, offer: String?, sites: List<CallIceEndpoint>, local: (String) -> Unit,
        ready: () -> Unit, failed: () -> Unit,
    ) = execute {
        check(direct == null && !video && voices.size < 3 && key !in voices)
        val peer = CallPeer(worker, ::post, local, ready, failed)
        voices[key] = peer
        try {
            peer.start(checkNotNull(factory), checkNotNull(mic), sites, offer)
        } catch (_: Exception) {
            peer.close()
            voices.remove(key)
            post(failed)
        }
    }

    fun voiceAnswer(key: Any, sdp: String) = execute { voices[key]?.answer(sdp) }
    fun dropVoice(key: Any) = execute { voices.remove(key)?.close() }

    private fun addCamera(owner: PeerConnectionFactory, peer: PeerConnection) {
        val cameras = Camera2Enumerator(app)
        val name = cameras.deviceNames.firstOrNull(cameras::isFrontFacing) ?: cameras.deviceNames.first()
        val lens = checkNotNull(cameras.createCapturer(name, object : CameraVideoCapturer.CameraEventsHandler {
            override fun onCameraError(message: String) = fail(CallFault.Camera)
            override fun onCameraDisconnected() = fail(CallFault.Camera)
            override fun onCameraFreezed(message: String) = fail(CallFault.Camera)
            override fun onCameraOpening(name: String) {}
            override fun onFirstFrameAvailable() {}
            override fun onCameraClosed() {}
        }))
        capturer = lens
        val texture = checkNotNull(SurfaceTextureHelper.create("mesh-camera", context))
        helper = texture
        val source = owner.createVideoSource(false)
        videoSource = source
        lens.initialize(texture, app, source.capturerObserver)
        val track = owner.createVideoTrack("camera", source)
        cameraTrack = track
        track.addSink(outgoing)
        videoSender = checkNotNull(peer.addTrack(track, listOf("mesh")))
        if (!closed.get()) lens.startCapture(640, 480, 24)
    }

    fun boardAction(action: CallBoard.() -> Unit) = execute {
        boardChannel?.change(action)
    }

    private fun releaseBoard() {
        offersBoard = false
        boardChannel?.close()
        boardChannel = null
    }

    fun answer(sdp: String, whiteboard: Boolean = false) = execute {
        if (!whiteboard) releaseBoard()
        direct?.answer(sdp)
    }

    fun microphone(enabled: Boolean) = execute {
        conference?.muted = !enabled
        mic?.setEnabled(enabled)
    }

    fun beginCapture(capture: CaptureRun, data: android.content.Intent) = execute {
        val access = sharing ?: return@execute
        if (!capture.accepting.get()) return@execute
        val feed = ScreenFeed(capture, resize = { target ->
            execute {
                if (presentation === target) {
                    try {
                        target.updateSize()
                    } catch (_: RuntimeException) {
                        capture.accepting.set(false)
                        post { access.stop(capture.key, failed = true) }
                    }
                }
            }
        }, stopped = { ended -> post { access.stop(ended.key) } })
        presentation = feed
        try {
            val sender = checkNotNull(videoSender)
            check(sender.track() != null && direct?.connected == true)
            check(checkNotNull(cameraTrack).setEnabled(false))
            if (capture.camera) capturer?.stopCapture()
            feed.start(app, data, checkNotNull(factory), checkNotNull(context), sender)
            post { access.started(capture) }
        } catch (_: Exception) {
            capture.accepting.set(false)
            post { access.stop(capture.key, failed = true) }
        }
    }

    fun endCapture(capture: CaptureRun) = execute {
        val feed = presentation
        if (feed?.run === capture) {
            presentation = null
            val restored = runCatching { videoSender?.setTrack(cameraTrack, false) == true }.getOrDefault(false)
            feed.close()
            if (!restored) return@execute fail()
            if (capture.camera && !closed.get()) {
                if ((app as? MeshTalkApplication)?.callVisible == true) {
                    capturer?.startCapture(640, 480, 24)
                    cameraTrack?.setEnabled(true)
                } else post(onCameraPaused)
            }
        }
        post { sharing?.finished(capture) }
    }

    fun camera(enabled: Boolean) = execute {
        if (presentation != null) return@execute
        if (enabled) capturer?.startCapture(640, 480, 24) else capturer?.stopCapture()
        cameraTrack?.setEnabled(enabled)
    }

    @Suppress("DEPRECATION")
    private fun takeFocus() {
        val attributes = AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
            .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build()
        val request = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
            .setAudioAttributes(attributes).setOnAudioFocusChangeListener({ change ->
                if (change < 0) fail(CallFault.Audio)
            }, main).build()
        check(audio.requestAudioFocus(request) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED)
        focus = request
        previousMode = audio.mode
        if (Build.VERSION.SDK_INT < 31) previousSpeaker = audio.isSpeakerphoneOn
        audio.mode = AudioManager.MODE_IN_COMMUNICATION
        if (Build.VERSION.SDK_INT >= 31) {
            val owner = CommunicationRoutes(audio, main, worker) { value -> post { onRoutes(value) } }
            routes = owner
            owner.start()
        }
    }

    fun selectOutput(choice: CallOutput?) = execute {
        if (Build.VERSION.SDK_INT >= 31) routes?.choose(choice)
    }

    @Suppress("DEPRECATION")
    fun speaker(enabled: Boolean, changed: (Boolean) -> Unit) = execute {
        if (Build.VERSION.SDK_INT >= 31) return@execute
        if (runCatching { audio.isSpeakerphoneOn = enabled || previousSpeaker }.isSuccess) {
            speakerSelected = enabled
        }
        val selected = speakerSelected
        post { changed(selected) }
    }

    @Suppress("DEPRECATION")
    fun close() {
        if (!closed.compareAndSet(false, true)) return
        sharing?.let {
            if (Looper.myLooper() == Looper.getMainLooper()) it.close() else main.post { it.close() }
        }
        worker.launch {
            conference?.stop()
            conference = null
            presentation?.close()
            presentation = null
            runCatching { mic?.setEnabled(false) }
            runCatching { capturer?.stopCapture() }
            runCatching { cameraTrack?.removeSink(outgoing) }
            runCatching { remote?.removeSink(incoming) }
            releaseBoard()
            direct?.close()
            voices.values.forEach { it.close() }
            voices.clear()
            runCatching { capturer?.dispose() }
            runCatching { helper?.dispose() }
            runCatching { cameraTrack?.dispose() }
            runCatching { videoSource?.dispose() }
            runCatching { mic?.dispose() }
            runCatching { micSource?.dispose() }
            runCatching { factory?.dispose() }
            context = null
            runCatching { graphics?.release() }
            if (Build.VERSION.SDK_INT >= 31) {
                routes?.close()
                routes = null
            } else if (speakerSelected) runCatching { audio.isSpeakerphoneOn = previousSpeaker }
            previousMode?.let { mode -> runCatching { audio.mode = mode } }
            focus?.let { runCatching { audio.abandonAudioFocusRequest(it) } }
            main.post { onReleased() }
        }
    }

    private companion object {
        val worker = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
        var initialized = false
    }
}
