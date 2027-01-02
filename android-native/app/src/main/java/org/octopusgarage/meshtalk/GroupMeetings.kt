package org.octopusgarage.meshtalk

import android.app.Application
import android.os.SystemClock
import androidx.compose.runtime.*
import java.util.UUID
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.IncomingVoiceSignal
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.MobileConference
import uniffi.mesh_talk_mobile.VoiceSignal

internal class MeetingInvite(val host: String, val account: String, val id: String, val expires: Long, val mode: MeetingMode)
internal data class MeetingPerson(val device: String, val name: String, val connected: Boolean)
internal data class MeetingView(
    val group: String, val name: String, val host: Boolean, val token: Any = Any(),
    val mode: MeetingMode = MeetingMode.Automatic,
    val phase: CallPhase = CallPhase.Preparing, val people: List<MeetingPerson> = emptyList(),
    val muted: Boolean = false, val speaker: Boolean = false, val routes: CallRoutes? = null,
    val message: Int? = null,
)

internal class GroupMeetings(
    private val app: Application, private val scope: CoroutineScope, private val io: CoroutineDispatcher,
    private val online: () -> MobileSession?, private val network: CallNetwork, private val available: () -> Boolean,
) {
    private class Room(
        val owner: MobileSession, val group: String, val id: String, val invitation: MeetingInvite?,
    ) {
        val invited = linkedSetOf<String>()
        var names = emptyMap<String, String>()
        lateinit var roster: MeetingRoster
        var media: CallMedia? = null
        var mode = invitation?.mode ?: MeetingMode.Automatic
        var audio: MeetingSound? = null
        var preparing: Job? = null
        var deadline: Job? = null
        var mediaDeadline: Job? = null
        var admission: MeetingRoster.Admission? = null
        var admissionTimer: Job? = null
        var announcements = 0
        var reached = false
    }

    private var current: Room? = null
    var view by mutableStateOf<MeetingView?>(null)
        private set
    var invites by mutableStateOf<Map<String, MeetingInvite>>(emptyMap())
        private set
    private var expiry: Job? = null

    private fun invites(next: Map<String, MeetingInvite>) {
        expiry?.cancel()
        val now = SystemClock.elapsedRealtime()
        invites = next.filterValues { it.expires > now }.toList().takeLast(16).toMap()
        val first = invites.values.minOfOrNull { it.expires } ?: return
        expiry = scope.launch {
            delay(first - now)
            invites(invites)
        }
    }

    fun enter(group: String, name: String, invite: MeetingInvite?, mode: MeetingMode = MeetingMode.Automatic) {
        val owner = online() ?: return
        if (view != null || !available() || invite !== invites[group]) return
        if (invite != null && invite.expires <= SystemClock.elapsedRealtime()) return
        val room = Room(owner, group, invite?.id ?: UUID.randomUUID().toString(), invite)
        current = room
        invites(emptyMap())
        view = MeetingView(group, name, invite == null)
        deadline(room, 45_000)
        room.preparing = scope.launch {
            try {
                val (me, targets, names) = withContext(io) {
                    val me = owner.identity()
                    check(owner.voiceMember(group, me.deviceId) == me.accountId)
                    val targets = if (invite == null) owner.voiceTargets(group) else {
                        check(owner.voiceMember(group, invite.host) == invite.account)
                        emptyList()
                    }
                    val members = owner.groupMembers(group).associate { it.accountId to (it.name ?: it.accountId.take(12)) }
                    Triple(me, targets, members)
                }
                if (current !== room || online() !== owner) return@launch
                if (targets.isEmpty() && invite == null) return@launch end(room, R.string.call_unreachable)
                room.mode = (invite?.mode ?: mode).choose(targets.size, me.routed && me.offices.callSignals)
                    ?: return@launch end(room, R.string.meeting_routes_required)
                room.names = names
                room.invited.addAll(targets)
                room.roster = MeetingRoster(me.deviceId, me.accountId, invite?.host ?: me.deviceId,
                    invite?.account ?: me.accountId, room.mode.capacity) { device, signal -> send(room, device, signal) }
                view = view?.copy(phase = CallPhase.Permission, mode = room.mode)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                end(room, R.string.call_unreachable)
            }
        }
    }

    fun permission(request: MeetingView, granted: Boolean) {
        val room = current ?: return
        if (view !== request || request.phase != CallPhase.Permission || online() !== room.owner) return
        if (!granted) return end(room, R.string.call_permission)
        val invite = room.invitation
        if (invite != null && invite.expires <= SystemClock.elapsedRealtime()) return end(room, R.string.call_timeout)
        view = request.copy(phase = CallPhase.Preparing)
        if (room.mode != MeetingMode.Eight) return begin(room, null)
        room.preparing = scope.launch {
            var opened: MobileConference? = null
            try {
                withContext(io + NonCancellable) { opened = room.owner.beginConference(room.group, room.id) }
                if (current !== room || online() !== room.owner) return@launch
                begin(room, checkNotNull(opened))
                opened = null
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                end(room, R.string.call_failed)
            } finally {
                opened?.close()
            }
        }
    }

    private fun begin(room: Room, distributed: MobileConference?) {
        val roster = room.roster
        val engine = CallMedia(app, false, {}, {}, { end(room, R.string.call_failed, notify = true) },
            onRoutes = { if (current === room) view = view?.copy(routes = it) })
        room.media = engine
        room.audio = if (distributed != null) {
            DistributedMeeting(scope, io, engine, distributed, { render(room) }) {
                end(room, R.string.call_failed, notify = true)
            }
        } else MeetingAudio(scope, room.owner, network, engine, { to, frame -> send(room, to, frame) },
            { render(room) }, { device ->
                if (current === room) {
                    roster.leave(device)
                    view = view?.copy(message = R.string.meeting_peer_failed)
                    sync(room)
                }
            })
        if (distributed == null) engine.startMeeting() else room.audio?.sync(roster)
        if (roster.leader) {
            room.announcements = room.invited.size
            for (device in room.invited.toList()) send(room, device, VoiceSignal.Announce)
            if (current === room) deadline(room, 120_000)
        } else {
            send(room, roster.host, VoiceSignal.Join)
            if (current === room) deadline(room, 20_000)
        }
        if (current === room) render(room)
    }

    private fun deadline(room: Room, millis: Long) {
        room.deadline?.cancel()
        room.deadline = scope.launch {
            delay(millis)
            end(room, R.string.call_timeout, notify = true)
        }
    }

    private fun render(room: Room) {
        if (current !== room) return
        val roster = room.roster
        val connected = room.audio?.connected.orEmpty()
        if (room.mode == MeetingMode.Eight) {
            if (roster.seats.size < 2 || connected.isNotEmpty()) {
                room.mediaDeadline?.cancel()
                room.mediaDeadline = null
            } else if (room.mediaDeadline == null) {
                room.mediaDeadline = scope.launch {
                    delay(30_000)
                    end(room, R.string.call_timeout, notify = true)
                }
            }
        }
        val peers = roster.seats.filterKeys { it != roster.self }.map { (device, seat) ->
            MeetingPerson(device, room.names[seat.account] ?: seat.account.take(12), device in connected)
        }
        view = view?.copy(
            phase = when {
                connected.isNotEmpty() -> CallPhase.Live
                roster.leader && room.reached && peers.isEmpty() -> CallPhase.Calling
                else -> CallPhase.Connecting
            },
            people = peers,
        )
    }

    private fun sync(room: Room) {
        if (current !== room) return
        val roster = room.roster
        if (roster.ended) return end(room, R.string.call_ended)
        if (roster.seats.size > 1) {
            room.deadline?.cancel()
            room.deadline = null
        } else if (roster.leader && room.deadline == null) deadline(room, 120_000)
        val pending = roster.pending
        if (pending !== room.admission) {
            room.admissionTimer?.cancel()
            room.admission = pending
            if (pending != null) room.admissionTimer = scope.launch {
                delay(10_000)
                roster.timeout(pending)
                sync(room)
            }
        }
        room.audio?.sync(roster)
        render(room)
    }

    private fun send(room: Room, device: String, signal: VoiceSignal, closing: Boolean = false) {
        val owner = room.owner
        fun relevant(): Boolean {
            if (closing) return true
            if (current !== room) return false
            return when (signal) {
                is VoiceSignal.Offer -> room.audio?.relevant(device, signal.connection) == true
                is VoiceSignal.Answer -> room.audio?.relevant(device, signal.connection) == true
                is VoiceSignal.Repair -> room.audio?.relevant(device, signal.connection) == true
                is VoiceSignal.Roster -> room.roster.current(signal)
                else -> true
            }
        }
        network.send(owner, if (closing) null else room, device, ::relevant, {
            if (room.mode == MeetingMode.Eight) owner.beginDistributedSignal(room.group, room.id, device, signal)
            else owner.beginVoiceSignal(room.group, room.id, device, signal)
        }) { success ->
            if (!closing && current === room) when (signal) {
                VoiceSignal.Announce -> {
                    room.announcements--
                    if (success && !room.reached) {
                        room.reached = true
                        render(room)
                    } else if (!success) room.invited.remove(device)
                    if (!room.reached && room.announcements == 0) end(room, R.string.call_unreachable)
                }
                VoiceSignal.Join -> if (!success && room.roster.joining) end(room, R.string.call_unreachable)
                is VoiceSignal.Roster -> {
                    room.roster.sent(device, signal, success)
                    sync(room)
                }
                else -> Unit
            }
        }
    }

    // Called by the existing inbox reader. No second signal consumer or
    // periodic membership poll. Resolve the union once per bounded page.
    suspend fun receive(owner: MobileSession, frames: List<IncomingVoiceSignal>) {
        if (owner !== online()) return
        val room = current
        if (room == null) {
            if (frames.isEmpty() || view != null) return
            val pending = invites.toMutableMap()
            for (frame in frames) {
                val old = pending[frame.group]
                val mode = if (frame.distributed) MeetingMode.Eight else MeetingMode.Four
                when (frame.signal) {
                    VoiceSignal.Announce -> {
                        pending.remove(frame.group)
                        pending[frame.group] = MeetingInvite(frame.device, frame.account, frame.meeting,
                            SystemClock.elapsedRealtime() + 120_000, mode)
                    }
                    VoiceSignal.End -> if (old?.host == frame.device && old.id == frame.meeting && old.mode == mode) pending.remove(frame.group)
                    else -> Unit
                }
            }
            if (pending != invites) invites(pending)
            return
        }
        if (owner !== room.owner) return
        val relevant = frames.filter { it.group == room.group && it.meeting == room.id &&
            it.distributed == (room.mode == MeetingMode.Eight) }
        if (relevant.any { it.signal == VoiceSignal.End && it.device == room.invitation?.host }) {
            return end(room, R.string.call_ended)
        }
        if (room.audio == null) return
        val roster = room.roster
        val ids = roster.watched().toMutableSet()
        for (frame in relevant) {
            if (ids.size >= 32) break
            ids += frame.device
            if (frame.device == roster.host) (frame.signal as? VoiceSignal.Roster)?.let { ids += it.devices }
        }
        val verified = try {
            withContext(io) {
                ids.mapNotNull { id -> owner.voiceMember(room.group, id)?.let { id to it } }.toMap()
            }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            return end(room, R.string.call_failed)
        }
        if (current !== room || owner !== online()) return
        roster.recheck(verified)
        if (roster.ended) return end(room, R.string.call_ended)
        sync(room)
        for (frame in relevant) {
            if (current !== room) break
            val device = frame.device
            if (verified[device] != frame.account) continue
            when (val signal = frame.signal) {
                VoiceSignal.Join -> roster.join(device, frame.account)
                VoiceSignal.Leave -> {
                    if (roster.joining && device == roster.host) return end(room, R.string.call_ended)
                    roster.leave(device)
                }
                is VoiceSignal.Ready -> roster.ready(device, signal.revision)
                is VoiceSignal.Roster -> roster.roster(device, signal, verified)
                else -> if (roster.seats[device]?.account == frame.account) room.audio?.receive(device, signal)
            }
            sync(room)
        }
    }

    fun remove(person: MeetingPerson) {
        val room = current ?: return
        if (room.audio == null || view?.people?.contains(person) != true) return
        room.roster.remove(person.device)
        sync(room)
    }

    fun toggleMute() {
        val media = current?.media ?: return
        val old = view ?: return
        media.microphone(old.muted)
        view = old.copy(muted = !old.muted)
    }

    fun chooseOutput(output: CallOutput?) { current?.media?.selectOutput(output) }

    fun toggleSpeaker() {
        val room = current ?: return
        room.media?.speaker(view?.speaker != true) { selected ->
            if (current === room) view = view?.copy(speaker = selected)
        }
    }

    fun leave(everyone: Boolean = false) {
        current?.let { end(it, null, notify = true, everyone = everyone) } ?: run { view = null }
    }

    fun reset() {
        current?.let { end(it, null) }
        invites(emptyMap())
        view = null
    }

    private fun end(room: Room, result: Int?, notify: Boolean = false, everyone: Boolean = false) {
        if (current !== room) return
        current = null
        room.deadline?.cancel()
        room.admissionTimer?.cancel()
        room.mediaDeadline?.cancel()
        room.preparing?.cancel()
        room.audio?.close()
        network.cancel(room)
        if (notify && room.audio != null && room.owner === online()) {
            val roster = room.roster
            val joined = roster.seats.keys + roster.host - roster.self
            for (device in joined) {
                send(room, device, if (everyone && roster.leader) VoiceSignal.End else VoiceSignal.Leave, closing = true)
            }
            if (roster.leader) {
                for (device in room.invited - joined) send(room, device, VoiceSignal.End, closing = true)
            }
        }
        view = if (result == null) null else view?.copy(phase = CallPhase.Ended, message = result,
            people = emptyList(), routes = null)
    }
}
