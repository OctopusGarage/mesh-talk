package org.octopusgarage.meshtalk

import java.util.UUID
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.CallIceEndpoint
import uniffi.mesh_talk_mobile.CallIceSetup
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.VoiceSignal

internal interface MeetingSound {
    val connected: Set<String>
    fun sync(roster: MeetingRoster)
    fun receive(device: String, signal: VoiceSignal) {}
    fun relevant(device: String, connection: String): Boolean = false
    fun close()
}

// One microphone, up to three full-duplex peers. A late SDK callback must
// match both the participant and the specific connection it came from.
internal class MeetingAudio(
    private val scope: CoroutineScope, private val owner: MobileSession, private val network: CallNetwork,
    private val media: CallMedia, private val send: (String, VoiceSignal) -> Unit,
    private val changed: () -> Unit, private val failed: (String) -> Unit,
) : MeetingSound {
    private val peers = mutableMapOf<String, Link>()
    override val connected get() = peers.filterValues { it.live }.keys.toSet()

    override fun sync(roster: MeetingRoster) {
        for ((device, link) in peers.toMap()) {
            if (roster.seats[device] !== link.exchange.seat) {
                peers.remove(device)
                link.release()
            }
        }
        for ((device, seat) in roster.seats) {
            if (device != roster.self && device !in peers) {
                val link = Link(device, VoiceExchange(seat))
                peers[device] = link
                if (seat.offer) link.start(null) else link.expect()
            }
        }
    }

    override fun receive(device: String, signal: VoiceSignal) {
        val link = peers[device] ?: return
        val exchange = link.exchange
        when (signal) {
            is VoiceSignal.Offer -> if (exchange.offer(signal)) link.start(signal.sdp)
            is VoiceSignal.Answer -> if (exchange.answer(signal)) media.voiceAnswer(link.token, signal.sdp)
            is VoiceSignal.Repair -> if (exchange.seat.offer && exchange.beginRepair(signal.connection, signal.revision)) {
                link.start(null)
            }
            else -> Unit
        }
    }

    override fun relevant(device: String, connection: String) = peers[device]?.exchange?.connection == connection

    // Core admits one credential request per session. Joiners may open
    // three peers together. Share only the in-flight result, never cache it.
    private var request: Deferred<List<CallIceEndpoint>>? = null
    private var setup: CallIceSetup? = null
    private var closed = false

    private suspend fun sites(): List<CallIceEndpoint> {
        val task = request ?: scope.async(start = CoroutineStart.LAZY) {
            try {
                network.sites(owner, { setup = it }) { !closed }
            } finally {
                request = null
            }
        }.also { request = it }
        return task.await()
    }

    override fun close() {
        closed = true
        request?.cancel()
        setup?.cancel()
        peers.values.forEach { it.release() }
        peers.clear()
        media.close()
    }

    private inner class Link(val device: String, val exchange: VoiceExchange) {
        var token = Any()
        var live = false
        private var preparing: Job? = null
        private var timer: Job? = null
        private var repairing = false

        fun expect() {
            timer?.cancel()
            val key = token
            timer = scope.launch {
                delay(20_000)
                if (token === key) failed(device)
            }
        }

        fun start(offer: String?) {
            if (offer == null && !exchange.start(UUID.randomUUID().toString())) return
            release()
            repairing = false
            val key = token
            expect()
            preparing = scope.launch {
                val sites = sites()
                if (key !== token) return@launch
                media.voice(key, offer, sites, { sdp ->
                    if (key === token) send(device, exchange.local(sdp))
                }, {
                    if (key === token) {
                        live = true
                        timer?.cancel()
                        timer = scope.launch {
                            delay(20_000)
                            if (token === key) exchange.stable()
                        }
                        changed()
                    }
                }, {
                    if (key === token && !repairing) disconnected()
                })
            }
            changed()
        }

        private fun disconnected() {
            val id = exchange.connection ?: return failed(device)
            val revision = exchange.seat.revision
            if (!exchange.beginRepair(id, revision)) return failed(device)
            if (exchange.seat.offer) return start(null)
            repairing = true
            live = false
            expect()
            send(device, VoiceSignal.Repair(id, revision))
            changed()
        }

        fun release() {
            timer?.cancel()
            preparing?.cancel()
            media.dropVoice(token)
            token = Any()
            live = false
        }
    }
}
