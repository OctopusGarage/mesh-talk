package org.octopusgarage.meshtalk

import uniffi.mesh_talk_mobile.VoiceSignal

// Keep the admission revision for the life of a pair, including repairs.
// Only the joining device originates offers. The other side requests repair.
internal class VoiceExchange(val seat: VoiceSeat) {
    var connection: String? = null
        private set
    private var replaces: String? = null
    private var recoverable = false
    private var requested = false
    private var cooling = false
    private var answered = false

    fun start(id: String): Boolean {
        if (!seat.offer || (connection != null && !requested)) return false
        return install(id, false)
    }

    fun offer(frame: VoiceSignal.Offer): Boolean {
        if (seat.offer || seat.revision != frame.revision || frame.replaces != connection) return false
        if (connection != null && (!recoverable || cooling || !frame.recovery)) return false
        return install(frame.connection, frame.recovery)
    }

    private fun install(id: String, recovery: Boolean): Boolean {
        if (id == connection) return false
        replaces = connection
        cooling = replaces != null
        connection = id
        recoverable = recovery
        requested = false
        answered = false
        return true
    }

    fun local(sdp: String): VoiceSignal {
        val id = checkNotNull(connection)
        return if (seat.offer) VoiceSignal.Offer(id, seat.revision, sdp, true, replaces)
        else VoiceSignal.Answer(id, seat.revision, sdp, true)
    }

    fun answer(frame: VoiceSignal.Answer): Boolean {
        if (!seat.offer || answered || seat.revision != frame.revision || frame.connection != connection) return false
        answered = true
        recoverable = frame.recovery
        return true
    }

    fun beginRepair(id: String, revision: ULong): Boolean {
        if (connection != id || revision != seat.revision || !recoverable || requested || cooling) return false
        requested = true
        return true
    }

    fun stable() { cooling = false }
}
