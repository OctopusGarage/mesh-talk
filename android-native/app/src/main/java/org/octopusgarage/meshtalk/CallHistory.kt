package org.octopusgarage.meshtalk

import android.os.SystemClock
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.CallCheckpoint
import uniffi.mesh_talk_mobile.CallDetails
import uniffi.mesh_talk_mobile.MobileSession

// Created only for an accepted call. Time the actual connection on the
// monotonic clock before queueing any storage work. Wall time locates a row.
internal class CallHistory(
    private val owner: MobileSession,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val report: (MobileSession, Exception) -> Unit,
    private val details: CallDetails,
) {
    private var connectedAt = 0L
    private var checkpoint: Deferred<CallCheckpoint?>? = null

    fun connected() {
        if (checkpoint != null) return
        connectedAt = SystemClock.elapsedRealtime()
        val connected = details.copy(startedMs = System.currentTimeMillis().toULong())
        checkpoint = scope.async(io) { save { owner.checkpointCall(connected) } }
    }

    fun end(interrupted: Boolean, remoteCancelled: Boolean) {
        val pending = checkpoint
        if (pending == null) {
            if (!remoteCancelled || details.outgoing) scope.launch(io) { save { owner.failedCall(details) } }
            return
        }
        val seconds = elapsedCallSeconds(connectedAt, SystemClock.elapsedRealtime())
        scope.launch(io) {
            val record = pending.await() ?: return@launch
            try {
                save { owner.finishCall(record, seconds, interrupted) }
            } finally {
                record.close()
            }
        }
    }

    private fun <T> save(write: () -> T): T? = try {
        write()
    } catch (cancel: CancellationException) {
        throw cancel
    } catch (error: Exception) {
        scope.launch(Dispatchers.Main.immediate) { report(owner, error) }
        null
    }
}

internal fun elapsedCallSeconds(started: Long, now: Long) =
    ((now - started).coerceAtLeast(0) / 1_000L).toULong()
