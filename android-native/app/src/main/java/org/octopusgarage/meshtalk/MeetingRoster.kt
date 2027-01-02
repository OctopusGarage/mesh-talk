package org.octopusgarage.meshtalk

import uniffi.mesh_talk_mobile.VoiceSignal

internal enum class MeetingMode(val capacity: Int) {
    Automatic(0), Four(4), Eight(8);

    fun choose(targets: Int, sharedRoutes: Boolean): MeetingMode? = when {
        this == Eight && !sharedRoutes -> null
        this != Automatic -> this
        sharedRoutes && targets >= 4 -> Eight
        else -> Four
    }
}

// Main-thread meeting state. Device addresses are authenticated by Core.
// Keep seat identities stable when later revisions only change other people.
internal class VoiceSeat(val account: String, val revision: ULong, val offer: Boolean)

internal class MeetingRoster(
    val self: String, private val account: String, val host: String, private val hostAccount: String,
    private val capacity: Int = 4,
    private val send: (String, VoiceSignal) -> Unit,
) {
    private val members = linkedMapOf(self to VoiceSeat(account, 0u, false))
    val seats: Map<String, VoiceSeat> get() = members
    val leader get() = self == host
    var joining = !leader
        private set
    var ended = false
        private set
    private var revision = 0uL
    private val queue = linkedMapOf<String, String>()
    private val excluded = mutableSetOf<String>()

    class Admission(val device: String, val account: String, val roster: VoiceSignal.Roster, val awaiting: MutableSet<String>)
    var pending: Admission? = null
        private set

    fun join(device: String, id: String) {
        if (!leader || ended || id in excluded || device in members || device in queue ||
            pending?.device == device || pending?.account == id || id in queue.values ||
            members.values.any { it.account == id } || members.size + queue.size +
            (if (pending?.let { it.device !in members } == true) 1 else 0) >= capacity) return
        queue[device] = id
        next()
    }

    private fun next() {
        if (pending != null || ended) return
        val (device, id) = queue.entries.firstOrNull() ?: return
        queue.remove(device)
        val existing = (members.keys - self).toMutableSet()
        val roster = VoiceSignal.Roster(++revision, members.keys.toList() + device)
        val request = Admission(device, id, roster, existing)
        pending = request
        if (existing.isEmpty()) admit(request) else existing.forEach { send(it, roster) }
    }

    fun ready(device: String, number: ULong) {
        val request = pending ?: return
        if (request.roster.revision == number && request.awaiting.remove(device) && request.awaiting.isEmpty()) {
            admit(request)
        }
    }

    private fun admit(request: Admission) {
        members[request.device] = VoiceSeat(request.account, revision, false)
        send(request.device, request.roster)
    }

    fun sent(device: String, roster: VoiceSignal.Roster, success: Boolean) {
        val request = pending ?: return
        if (request.roster != roster) return
        if (!success && (device == request.device || device in request.awaiting)) {
            timeout(request)
        } else if (success && device == request.device) {
            pending = null
            next()
        }
    }

    fun timeout(request: Admission) {
        if (request === pending) leave(request.device)
    }

    fun remove(device: String) {
        if (!leader || device == self) return
        val peer = members[device] ?: return
        excluded.add(peer.account)
        send(device, VoiceSignal.End)
        leave(device)
    }

    fun leave(device: String) {
        if (device == self) return
        if (queue.remove(device) != null) return
        if (members.remove(device) == null && pending?.device != device) return
        if (leader) {
            // A changed roster invalidates every acknowledgement for the proposal.
            val interrupted = pending
            pending = null
            if (interrupted != null && interrupted.device != device) {
                members.remove(interrupted.device)
                send(interrupted.device, VoiceSignal.End)
            }
            val update = VoiceSignal.Roster(++revision, members.keys.toList())
            (members.keys - self).forEach { send(it, update) }
            next()
        } else if (members.size == 1) ended = true
    }

    fun roster(device: String, proposal: VoiceSignal.Roster, verified: Map<String, String>) {
        val devices = proposal.devices
        if (leader || ended || device != host || proposal.revision <= revision || (!joining && host !in members) ||
            devices.size !in 2..capacity || host !in devices || self !in devices ||
            verified[host] != hostAccount || verified[self] != account ||
            devices.mapNotNull(verified::get).toSet().size != devices.size ||
            devices.any { members[it]?.account?.let { id -> id != verified[it] } == true }) return
        revision = proposal.revision
        members.keys.retainAll(devices.toSet())
        devices.forEach { id ->
            members.getOrPut(id) { VoiceSeat(verified.getValue(id), revision, joining) }
        }
        if (!joining) send(host, VoiceSignal.Ready(revision))
        joining = false
    }

    fun recheck(verified: Map<String, String>) {
        if (verified[self] != account || (joining && verified[host] != hostAccount)) {
            ended = true
            return
        }
        queue.entries.removeAll { verified[it.key] != it.value }
        pending?.let { if (verified[it.device] != it.account) leave(it.device) }
        members.filter { (device, seat) -> verified[device] != seat.account }.keys.forEach(::leave)
    }

    fun current(roster: VoiceSignal.Roster) = roster.revision == revision

    fun watched() = members.keys + queue.keys + listOfNotNull(pending?.device, host.takeIf { joining })
}
