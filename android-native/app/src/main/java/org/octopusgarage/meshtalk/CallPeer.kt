package org.octopusgarage.meshtalk

import kotlinx.coroutines.*
import org.webrtc.*
import uniffi.mesh_talk_mobile.CallIceEndpoint

// Each connection has independent gathering, recovery and teardown.
// The factory, physical devices and serial worker belong to CallMedia.
internal class CallPeer(
    private val worker: CoroutineScope,
    private val deliver: (() -> Unit) -> Unit,
    private val onLocal: (String) -> Unit,
    private val onConnected: () -> Unit,
    private val onFailure: () -> Unit,
    private val onRemote: (PeerConnection) -> Unit = {},
) : PeerConnection.Observer {
    private var connection: PeerConnection? = null
    @Volatile private var closed = false
    var connected = false
        private set
    private val description = LocalCallDescription()
    private var grace: Job? = null
    private var siteRelay = false
    private var relayDeadline: Job? = null

    private fun post(action: () -> Unit) = deliver { if (!closed) action() }
    private fun fail() = post(onFailure)

    private fun execute(action: () -> Unit) {
        if (closed) return
        worker.launch {
            if (!closed) safely(action)
        }
    }

    private fun safely(action: () -> Unit) {
        try {
            action()
        } catch (_: Exception) {
            fail()
        } catch (_: LinkageError) {
            fail()
        }
    }

    fun start(
        owner: PeerConnectionFactory, mic: AudioTrack, sites: List<CallIceEndpoint>, offer: String?,
        prepare: (PeerConnection) -> Unit = {},
    ) {
        // Only a local, connection-scoped grant can provide these endpoints.
        // ICE chooses the actual path. Do not log credentials or candidates.
        siteRelay = sites.any { site -> site.urls.any { it.startsWith("turn:") || it.startsWith("turns:") } }
        val servers = sites.map { site ->
            PeerConnection.IceServer.builder(site.urls).apply {
                site.username?.let { setUsername(it) }
                site.credential?.let { setPassword(it) }
            }.createIceServer()
        }
        fun create(choices: List<PeerConnection.IceServer>): PeerConnection? {
            val config = PeerConnection.RTCConfiguration(choices).apply {
                sdpSemantics = PeerConnection.SdpSemantics.UNIFIED_PLAN
                continualGatheringPolicy = PeerConnection.ContinualGatheringPolicy.GATHER_ONCE
            }
            return owner.createPeerConnection(config, this)
        }
        // A syntactically valid office reply can name a transport this SDK
        // cannot use. Retry initialization once with direct candidates.
        val selected = if (servers.isEmpty()) null else runCatching { create(servers) }.getOrNull()
        val peer = selected ?: run {
            siteRelay = false
            checkNotNull(create(emptyList()))
        }
        connection = peer
        checkNotNull(peer.addTrack(mic, listOf("mesh")))
        prepare(peer)
        if (offer == null) createLocal(peer, true)
        else setRemote(peer, SessionDescription.Type.OFFER, offer)
    }

    fun answer(sdp: String) = safely {
        if (!closed) setRemote(checkNotNull(connection), SessionDescription.Type.ANSWER, sdp)
    }

    fun close() {
        closed = true
        grace?.cancel()
        relayDeadline?.cancel()
        runCatching { connection?.dispose() }
        connection = null
    }

    private inner class Sdp(
        val created: ((SessionDescription) -> Unit)? = null, val applied: (() -> Unit)? = null,
    ) : SdpObserver {
        override fun onCreateSuccess(description: SessionDescription) = execute { created?.invoke(description) }
        override fun onSetSuccess() = execute { applied?.invoke() }
        override fun onCreateFailure(error: String) = fail()
        override fun onSetFailure(error: String) = fail()
    }

    private fun createLocal(peer: PeerConnection, offer: Boolean) {
        val made = Sdp(created = { description ->
            peer.setLocalDescription(Sdp(applied = {
                val gate = this@CallPeer.description
                publish(gate.applied(siteRelay, ::local))
                if (siteRelay && !gate.published) relayDeadline = worker.launch {
                    delay(4_000)
                    if (!closed) execute { publish(gate.relayDeadline(::local)) }
                }
            }), description)
        })
        if (offer) peer.createOffer(made, MediaConstraints()) else peer.createAnswer(made, MediaConstraints())
    }

    private fun local() = connection?.localDescription?.description

    private fun publish(sdp: String?) {
        if (sdp == null) return
        relayDeadline?.cancel()
        relayDeadline = null
        post { onLocal(sdp) }
        if (connected) post(onConnected)
    }

    private fun setRemote(peer: PeerConnection, type: SessionDescription.Type, sdp: String) {
        peer.setRemoteDescription(Sdp(applied = {
            onRemote(peer)
            if (type == SessionDescription.Type.OFFER) createLocal(peer, false)
        }), SessionDescription(type, sdp))
    }

    override fun onIceGatheringChange(state: PeerConnection.IceGatheringState) = execute {
        publish(description.gathering(state == PeerConnection.IceGatheringState.COMPLETE, ::local))
    }

    override fun onIceCandidate(candidate: IceCandidate) = execute {
        publish(description.candidate(::local))
    }

    override fun onConnectionChange(state: PeerConnection.PeerConnectionState) = execute {
        when (state) {
            PeerConnection.PeerConnectionState.CONNECTED -> {
                grace?.cancel()
                connected = true
                if (description.published) post(onConnected)
            }
            PeerConnection.PeerConnectionState.DISCONNECTED -> {
                connected = false
                if (grace?.isActive != true) grace = worker.launch {
                    delay(8_000)
                    if (!connected) fail()
                }
            }
            PeerConnection.PeerConnectionState.FAILED, PeerConnection.PeerConnectionState.CLOSED -> fail()
            else -> Unit
        }
    }

    override fun onIceConnectionChange(state: PeerConnection.IceConnectionState) {}
    override fun onIceConnectionReceivingChange(receiving: Boolean) {}
    override fun onIceCandidatesRemoved(candidates: Array<out IceCandidate>) {}
    override fun onSignalingChange(state: PeerConnection.SignalingState) {}
    override fun onAddStream(stream: MediaStream) {}
    override fun onRemoveStream(stream: MediaStream) {}
    override fun onRenegotiationNeeded() {}
    override fun onDataChannel(channel: DataChannel) = execute { channel.dispose() }
}
