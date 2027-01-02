package org.octopusgarage.meshtalk

import kotlinx.coroutines.*
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import uniffi.mesh_talk_mobile.CallDispatch
import uniffi.mesh_talk_mobile.CallIceEndpoint
import uniffi.mesh_talk_mobile.CallIceSetup
import uniffi.mesh_talk_mobile.MobileSession

// One bounded queue for direct calls and meeting controls. Only the short
// reservation touches the session's serial dispatcher. Never wait there.
internal class CallNetwork(
    private val scope: CoroutineScope, private val io: CoroutineDispatcher,
    private val online: () -> MobileSession?,
) {
    private val lanes = Semaphore(6)
    private var pending = 0
    private var epoch = 0L
    private val active = mutableMapOf<CallDispatch, Pair<Any?, String>>()

    fun send(
        owner: MobileSession, attempt: Any?, device: String,
        relevant: () -> Boolean, begin: () -> CallDispatch,
        completed: (Boolean) -> Unit,
    ) {
        val network = epoch
        fun current() = network == epoch && online() === owner && relevant()
        if (pending >= 128) {
            if (current()) completed(false)
            return
        }
        pending++
        scope.launch {
            val success = try {
                lanes.withPermit {
                    if (!current()) return@launch
                    var opened: CallDispatch? = null
                    try {
                        withContext(io + NonCancellable) { opened = begin() }
                        val work = checkNotNull(opened)
                        if (!current()) return@launch
                        active[work] = attempt to device
                        withContext(Dispatchers.IO) { work.finish() }
                    } finally {
                        opened?.let { work ->
                            active.remove(work)
                            withContext(Dispatchers.IO + NonCancellable) { work.close() }
                        }
                    }
                }
                true
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                false
            } finally {
                pending--
            }
            if (current()) completed(success)
        }
    }

    fun cancel(attempt: Any, devices: Set<String>? = null) {
        for ((work, recipient) in active) {
            if (recipient.first === attempt && (devices == null || recipient.second in devices)) {
                scope.launch(Dispatchers.IO + NonCancellable) { runCatching { work.cancel() } }
            }
        }
    }

    fun reset() {
        epoch++
        for (work in active.keys) {
            scope.launch(Dispatchers.IO + NonCancellable) { runCatching { work.cancel() } }
        }
    }

    suspend fun sites(
        owner: MobileSession, setupChanged: (CallIceSetup?) -> Unit, current: () -> Boolean,
    ): List<CallIceEndpoint> {
        var opened: CallIceSetup? = null
        return try {
            withContext(io) { opened = owner.beginCallIce() }
            val setup = opened ?: return emptyList()
            if (!current() || online() !== owner) return emptyList()
            setupChanged(setup)
            withContext(Dispatchers.IO) { setup.waitForReply() }
            if (!current() || online() !== owner) return emptyList()
            withContext(io) { owner.finishCallIce(setup) }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            emptyList()
        } finally {
            setupChanged(null)
            opened?.close()
        }
    }
}
