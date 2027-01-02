package org.octopusgarage.meshtalk

import android.app.Application
import android.os.SystemClock
import androidx.compose.runtime.*
import java.util.UUID
import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import uniffi.mesh_talk_mobile.CallDispatch
import uniffi.mesh_talk_mobile.CallIceEndpoint
import uniffi.mesh_talk_mobile.CallIceSetup
import uniffi.mesh_talk_mobile.CallDetails
import uniffi.mesh_talk_mobile.DirectSignal
import uniffi.mesh_talk_mobile.IncomingCallSignal
import uniffi.mesh_talk_mobile.MobileSession

internal enum class CallPhase { Incoming, Permission, Preparing, Calling, Ringing, Selecting, Connecting, Live, Ended }

internal data class CallView(
    val id: String, val account: String, val name: String, val video: Boolean,
    val phase: CallPhase, val muted: Boolean = false, val camera: Boolean = video,
    val speaker: Boolean = false, val outcome: Int? = null,
    val routes: CallRoutes? = null,
    val board: BoardState = BoardState(), val outgoing: Boolean = false, val lifetime: Any = Any(),
)

// All decisions and callbacks run on main. A call object is a lifetime token,
// even if a different peer reuses a remote call ID.
internal class DirectCalls(
    private val app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val online: () -> MobileSession?,
    private val report: (MobileSession, Exception) -> Unit,
    private val onIncoming: (Boolean) -> Unit,
    private val available: () -> Boolean,
) {
    private class Attempt(
        val owner: MobileSession,
        val peers: CallSelection,
        val offer: DirectSignal.Offer? = null,
    ) {
        var media: CallMedia? = null
        var setup: CallIceSetup? = null
        var preparing: Job? = null
        var history: CallHistory? = null
        var deadline: Job? = null
        var retry: Job? = null
        var answered = false
        var grants = 0
        val sends = mutableMapOf<CallDispatch, String>()
    }

    private var shown by mutableStateOf<CallView?>(null)
    var view: CallView?
        get() = shown
        private set(value) {
            val wasIncoming = shown?.phase == CallPhase.Incoming
            shown = value
            val incoming = value?.phase == CallPhase.Incoming
            if (wasIncoming != incoming) onIncoming(incoming)
        }
    val media get() = current?.media
    private var current: Attempt? = null
    var sketch by mutableStateOf<CallSketch?>(null)
        private set

    fun discard(previous: CallSketch) {
        if (sketch === previous) sketch = null
    }

    fun dismissBoard(call: CallView) {
        val visible = view ?: return
        if (visible.lifetime !== call.lifetime || visible.board.id != call.board.id ||
            visible.board.phase != BoardPhase.Ended) return
        if (!visible.board.available) view = visible.copy(board = BoardState())
        else boardAction(call) { dismiss() }
    }

    fun boardAction(call: CallView, action: CallBoard.() -> Unit) {
        val attempt = current ?: return
        if (call.phase != CallPhase.Live || view?.phase != CallPhase.Live || view?.lifetime !== call.lifetime ||
            call.id != attempt.peers.id || call.account != attempt.peers.account ||
            online() !== attempt.owner || view?.board?.id != call.board.id) return
        val expected = call.board.id
        attempt.media?.boardAction { if (state.id == expected) action() }
    }

    private val retired = RecentCalls()
    private var generation = 0L
    private var networkEpoch = 0L
    private val lanes = Semaphore(6)
    private var pending = 0

    fun dial(account: String, name: String, video: Boolean) {
        val owner = online() ?: return
        if (view != null || !available()) return
        sketch = null
        val id = UUID.randomUUID().toString()
        val ticket = ++generation
        view = CallView(id, account, name, video, CallPhase.Preparing, outgoing = true)
        scope.launch {
            val targets = try { withContext(io) { owner.callTargets(account) } }
            catch (cancel: CancellationException) { throw cancel }
            catch (_: Exception) { emptyList() }
            if (ticket != generation || online() !== owner) return@launch
            if (targets.isEmpty()) {
                ended(R.string.call_unreachable)
                return@launch
            }
            val attempt = Attempt(owner, CallSelection(account, id, targets))
            current = attempt
            transition(attempt, CallPhase.Permission, 45_000)
        }
    }

    fun receive(owner: MobileSession, signals: List<IncomingCallSignal>) {
        if (online() !== owner) return
        for (event in signals) receiveOne(owner, event)
    }

    private fun receiveOne(owner: MobileSession, event: IncomingCallSignal) {
        val device = event.device
        val id = event.callId
        val signal = event.signal
        val attempt = current
        val now = SystemClock.elapsedRealtime()
        if (signal is DirectSignal.Offer) {
            if (retired.contains(device, id, now)) return
            if (attempt != null && attempt.peers.accepts(event.account, device, id)) {
                if (attempt.offer == signal && signal.acknowledge) send(attempt, device, DirectSignal.Ringing)
                return
            }
            if (view?.phase == CallPhase.Ended) view = null
            if (view != null || !available()) {
                retired.retire(device, id, now)
                sendDetached(owner, event.account, device, id, DirectSignal.Busy)
                return
            }
            val incoming = Attempt(owner, CallSelection(event.account, id, listOf(device)), signal)
            incoming.peers.pick(device)
            current = incoming
            view = CallView(id, event.account, event.name, signal.video, CallPhase.Incoming)
            transition(incoming, CallPhase.Incoming, 30_000)
            if (signal.acknowledge) send(incoming, device, DirectSignal.Ringing)
            return
        }
        if (attempt == null || !attempt.peers.accepts(event.account, device, id)) {
            if (signal == DirectSignal.Hangup || signal == DirectSignal.Elsewhere) retired.retire(device, id, now)
            return
        }
        val phase = view?.phase
        when (signal) {
            DirectSignal.Ringing -> if (attempt.offer == null && phase in outgoing &&
                attempt.peers.acknowledge(device) && phase == CallPhase.Calling) {
                transition(attempt, CallPhase.Ringing, 20_000)
            }
            DirectSignal.Request -> if (attempt.offer == null && !attempt.answered &&
                (phase in outgoing || phase == CallPhase.Connecting) && attempt.grants < 3) {
                if (phase in outgoing) select(attempt, device)
                if (device == attempt.peers.winner) {
                    attempt.grants++
                    send(attempt, device, DirectSignal.Grant)
                }
            }
            DirectSignal.Grant -> if (attempt.offer != null && phase == CallPhase.Selecting) {
                attempt.retry?.cancel()
                transition(attempt, CallPhase.Permission, 30_000)
            }
            is DirectSignal.Answer -> if (attempt.offer == null && !attempt.answered &&
                (phase in outgoing || phase == CallPhase.Connecting)) {
                if (phase in outgoing) select(attempt, device)
                if (device != attempt.peers.winner) return
                beginHistory(attempt, device)
                attempt.answered = true
                transition(attempt, CallPhase.Connecting, 20_000)
                attempt.media?.answer(signal.sdp, signal.whiteboard)
            }
            is DirectSignal.Offer -> Unit
            else -> {
                retired.retire(device, id, now)
                if (attempt.peers.finish(device)) end(attempt, when (signal) {
                    DirectSignal.Decline -> R.string.call_declined
                    DirectSignal.Busy -> R.string.call_busy
                    DirectSignal.Elsewhere -> R.string.call_elsewhere
                    DirectSignal.Failed -> R.string.call_failed
                    else -> R.string.call_ended
                }, remoteCancelled = signal == DirectSignal.Hangup || signal == DirectSignal.Elsewhere)
            }
        }
    }

    private fun beginHistory(attempt: Attempt, device: String) {
        val call = view ?: return
        attempt.history = CallHistory(attempt.owner, scope, io, report, CallDetails(
            call.account, device, call.id, System.currentTimeMillis().toULong(),
            outgoing = attempt.offer == null, video = call.video,
        ))
    }

    private fun select(attempt: Attempt, device: String) {
        val others = attempt.peers.pick(device) ?: return
        attempt.retry?.cancel()
        transition(attempt, CallPhase.Connecting, 45_000)
        cancelSends(attempt, others)
        for (other in others) {
            retired.retire(other, attempt.peers.id, SystemClock.elapsedRealtime())
            sendDetached(attempt.owner, attempt.peers.account, other, attempt.peers.id, DirectSignal.Elsewhere)
        }
    }

    fun accept() {
        val attempt = current ?: return
        if (view?.phase != CallPhase.Incoming) return
        val peer = attempt.peers.winner ?: return
        sketch = null
        beginHistory(attempt, peer)
        if (attempt.offer?.selectBeforeMedia != true) {
            transition(attempt, CallPhase.Permission, 30_000)
            return
        }
        transition(attempt, CallPhase.Selecting, 45_000)
        attempt.retry = scope.launch {
            repeat(3) { round ->
                if (round > 0) delay(6_000)
                if (current !== attempt || view?.phase != CallPhase.Selecting) return@launch
                send(attempt, peer, DirectSignal.Request)
            }
        }
    }

    fun cameraUnavailable(request: CallView) {
        val attempt = current ?: return
        if (view === request && request.video && request.phase == CallPhase.Permission) {
            end(attempt, R.string.call_camera_unavailable, DirectSignal.Failed)
        }
    }

    fun permission(request: CallView, granted: Boolean) {
        val attempt = current ?: return
        if (view !== request || request.phase != CallPhase.Permission || online() !== attempt.owner) return
        if (!granted) return end(attempt, R.string.call_permission, DirectSignal.Decline)
        transition(attempt, CallPhase.Preparing, 25_000)
        attempt.preparing = scope.launch {
            val sites = callSites(attempt)
            if (current !== attempt || online() !== attempt.owner || view?.phase != CallPhase.Preparing) return@launch
            startMedia(attempt, request, sites)
        }
    }

    private suspend fun callSites(attempt: Attempt): List<CallIceEndpoint> {
        var opened: CallIceSetup? = null
        return try {
            val owner = attempt.owner
            withContext(io) {
                opened = owner.beginCallIce()
            }
            val setup = opened ?: return emptyList()
            if (current !== attempt || online() !== owner) return emptyList()
            attempt.setup = setup
            withContext(Dispatchers.IO) { setup.waitForReply() }
            if (current !== attempt || online() !== owner) return emptyList()
            withContext(io) { owner.finishCallIce(setup) }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            // Site credentials are optional. Keep direct candidates usable.
            emptyList()
        } finally {
            attempt.setup = null
            opened?.close()
        }
    }

    private fun startMedia(attempt: Attempt, request: CallView, sites: List<CallIceEndpoint>) {
        val engine = CallMedia(app, request.video, onLocal = { sdp ->
            if (current === attempt) publish(attempt, sdp)
        }, onConnected = {
            if (current === attempt && attempt.answered) {
                attempt.history?.connected()
                transition(attempt, CallPhase.Live)
            }
        }, onCameraPaused = {
            if (current === attempt) view = view?.copy(camera = false)
        }, onBoard = { value ->
            if (current === attempt) view = view?.copy(board = value)
        }, onRoutes = { value ->
            if (current === attempt) view = view?.copy(routes = value)
        }, onFailure = { fault ->
            val reason = if (fault == CallFault.Camera) R.string.call_camera_unavailable else R.string.call_failed
            if (current === attempt) end(attempt, reason, DirectSignal.Failed)
        })
        attempt.media = engine
        engine.start(attempt.offer?.sdp, sites, whiteboard = attempt.offer?.whiteboard ?: true)
    }

    private fun publish(attempt: Attempt, sdp: String) {
        if (attempt.offer != null) {
            attempt.answered = true
            transition(attempt, CallPhase.Connecting, 30_000)
            send(attempt, checkNotNull(attempt.peers.winner), DirectSignal.Answer(sdp, attempt.media?.offersBoard == true))
            return
        }
        val offer = DirectSignal.Offer(sdp, view?.video == true, acknowledge = true,
            selectBeforeMedia = true, whiteboard = attempt.media?.offersBoard == true)
        transition(attempt, CallPhase.Calling, 45_000)
        for (device in attempt.peers.targets) send(attempt, device, offer)
        attempt.retry = scope.launch {
            delay(6_000)
            if (current === attempt && view?.phase in outgoing) {
                for (device in attempt.peers.unconfirmed) send(attempt, device, offer)
            }
        }
    }

    private fun transition(attempt: Attempt, phase: CallPhase, timeout: Long = 0L) {
        attempt.deadline?.cancel()
        view = view?.copy(phase = phase)
        if (timeout > 0) attempt.deadline = scope.launch {
            delay(timeout)
            if (current === attempt) end(attempt, R.string.call_timeout, DirectSignal.Hangup)
        }
    }

    private fun send(attempt: Attempt, device: String, signal: DirectSignal) {
        dispatch(attempt.owner, attempt.peers.account, device, attempt.peers.id, signal, attempt)
    }

    private fun sendDetached(owner: MobileSession, account: String, device: String, id: String, signal: DirectSignal) {
        dispatch(owner, account, device, id, signal, null)
    }

    private fun dispatch(
        owner: MobileSession, account: String, device: String, id: String,
        signal: DirectSignal, attempt: Attempt?,
    ) {
        if (pending >= 128) return
        val network = networkEpoch
        fun relevant(): Boolean {
            if (online() !== owner || network != networkEpoch) return false
            // A redial must not suppress the previous call's hangup.
            if (attempt == null) return true
            if (current !== attempt || !attempt.peers.accepts(account, device, id)) return false
            return when (signal) {
                is DirectSignal.Offer -> attempt.peers.winner == null && view?.phase in outgoing
                DirectSignal.Request -> view?.phase == CallPhase.Selecting
                else -> true
            }
        }
        pending++
        scope.launch {
            try {
                lanes.withPermit {
                    if (!relevant()) return@withPermit
                    var opened: CallDispatch? = null
                    try {
                        withContext(io + NonCancellable) { opened = owner.beginCallSignal(account, device, id, signal) }
                        val work = checkNotNull(opened)
                        if (!relevant()) return@withPermit
                        attempt?.sends?.put(work, device)
                        withContext(Dispatchers.IO) { work.finish() }
                    } finally {
                        opened?.let { work ->
                            attempt?.sends?.remove(work)
                            withContext(Dispatchers.IO + NonCancellable) { work.close() }
                        }
                    }
                }
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                if (attempt != null && relevant() && signal is DirectSignal.Answer && view?.phase != CallPhase.Live) {
                    end(attempt, R.string.call_failed, DirectSignal.Failed)
                }
            } finally {
                pending--
            }
        }
    }

    private fun cancelSends(attempt: Attempt, devices: Set<String>? = null) {
        for ((work, device) in attempt.sends) {
            if (devices == null || device in devices) {
                scope.launch(Dispatchers.IO + NonCancellable) { runCatching { work.cancel() } }
            }
        }
    }

    private fun end(
        attempt: Attempt, outcome: Int?, signal: DirectSignal? = null,
        remoteCancelled: Boolean = false, reset: Boolean = false,
    ) {
        if (current !== attempt) return
        if (!reset && online() === attempt.owner) {
            val call = view
            if (call != null && call.board.marks.isNotEmpty()) {
                sketch = CallSketch(call.account, call.name, call.board.marks)
            }
        }
        current = null
        attempt.deadline?.cancel()
        attempt.retry?.cancel()
        attempt.preparing?.cancel()
        attempt.setup?.cancel()
        attempt.media?.close()
        attempt.history?.end(
            interrupted = reset || outcome == R.string.call_failed || signal == DirectSignal.Failed,
            remoteCancelled = reset || remoteCancelled,
        )
        cancelSends(attempt)
        for (device in attempt.peers.targets) {
            retired.retire(device, attempt.peers.id, SystemClock.elapsedRealtime())
            if (signal != null) sendDetached(attempt.owner, attempt.peers.account, device, attempt.peers.id, signal)
        }
        if (outcome == null) view = null else ended(outcome)
    }

    private fun ended(message: Int) { view = view?.copy(phase = CallPhase.Ended, outcome = message, routes = null, board = BoardState()) }

    fun hangUp() {
        val attempt = current
        if (attempt == null) {
            generation++
            view = null
        } else end(attempt, null, if (view?.phase == CallPhase.Incoming) DirectSignal.Decline else DirectSignal.Hangup)
    }

    fun reset() {
        networkEpoch++
        generation++
        current?.let { end(it, null, reset = true) }
        sketch = null
        retired.clear()
        view = null
    }

    fun toggleMute() {
        val call = view ?: return
        media?.microphone(call.muted)
        view = call.copy(muted = !call.muted)
    }

    fun toggleCamera() {
        if (media?.sharing?.busy == true) return
        val call = view ?: return
        media?.camera(!call.camera)
        view = call.copy(camera = !call.camera)
    }

    fun chooseOutput(call: CallView, choice: CallOutput?) {
        if (view === call && call.phase == CallPhase.Live) current?.media?.selectOutput(choice)
    }

    fun toggleSpeaker() {
        val call = view ?: return
        val attempt = current ?: return
        attempt.media?.speaker(!call.speaker) { selected ->
            if (current === attempt) view = view?.copy(speaker = selected)
        }
    }

    private companion object {
        val outgoing = setOf(CallPhase.Calling, CallPhase.Ringing)
    }
}
