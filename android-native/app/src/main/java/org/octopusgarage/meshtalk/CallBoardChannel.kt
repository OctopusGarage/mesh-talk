package org.octopusgarage.meshtalk

import android.os.Handler
import android.os.SystemClock
import java.nio.ByteBuffer
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.webrtc.DataChannel
import org.webrtc.PeerConnection

// Only the ordered stream created by this endpoint participates. Native
// observer buffers expire on callback return. Bound handoff and retire
// just the whiteboard on overflow, keeping the audio/video session alive.
internal class CallBoardChannel private constructor(
    private val channel: DataChannel, caller: Boolean,
    private val worker: CoroutineScope, private val main: Handler,
    private val publish: (BoardState) -> Unit,
) : DataChannel.Observer {
    private val board = CallBoard(caller, ::send)
    private val admitted = AtomicBoolean(true)
    private val inbound = AtomicInteger()
    private val statePending = AtomicBoolean()
    private val latest = AtomicReference<BoardState?>(null)
    private var deadline: Job? = null
    private var opened = false
    private var released = false

    companion object {
        fun open(
            peer: PeerConnection, caller: Boolean, worker: CoroutineScope, main: Handler, publish: (BoardState) -> Unit,
        ): CallBoardChannel? {
            val channel = runCatching {
                peer.createDataChannel(BOARD_CHANNEL, DataChannel.Init().apply {
                    negotiated = true
                    ordered = true
                    id = BOARD_STREAM
                })
            }.getOrNull() ?: return null
            val owner = CallBoardChannel(channel, caller, worker, main, publish)
            return try {
                channel.registerObserver(owner)
                owner.onStateChange()
                owner
            } catch (_: RuntimeException) {
                owner.close()
                null
            }
        }
    }

    private fun send(frame: BoardFrame): Boolean {
        if (!admitted.get()) return false
        return try {
            if (channel.state() != DataChannel.State.OPEN || !frame.canSend(channel.bufferedAmount())) return false
            val bytes = frame.encode() ?: return false
            channel.send(DataChannel.Buffer(ByteBuffer.wrap(bytes), false))
        } catch (_: RuntimeException) {
            false
        }
    }

    override fun onBufferedAmountChange(previousAmount: Long) {}

    override fun onStateChange() {
        if (!admitted.get() || !statePending.compareAndSet(false, true)) return
        worker.launch {
            statePending.set(false)
            if (!admitted.get()) return@launch
            when (runCatching { channel.state() }.getOrNull()) {
                DataChannel.State.OPEN -> if (!opened) {
                    opened = true
                    change { opened() }
                }
                DataChannel.State.CONNECTING -> Unit
                else -> terminate()
            }
        }
    }

    override fun onMessage(buffer: DataChannel.Buffer) {
        if (!admitted.get() || buffer.binary || buffer.data.remaining() !in 1..BOARD_FRAME) return
        if (inbound.incrementAndGet() > 16) {
            inbound.decrementAndGet()
            if (admitted.compareAndSet(true, false)) worker.launch { terminate() }
            return
        }
        val bytes = ByteArray(buffer.data.remaining())
        buffer.data.get(bytes)
        worker.launch {
            try {
                if (!admitted.get()) return@launch
                val frame = decodeBoardFrame(bytes) ?: return@launch
                change { receive(frame, SystemClock.elapsedRealtime()) }
            } finally {
                inbound.decrementAndGet()
            }
        }
    }

    // All mutations, including local actions, execute on the peer's media worker.
    fun change(action: CallBoard.() -> Unit) {
        if (!admitted.get()) return
        val previous = board.state
        board.action()
        val state = board.state
        if (state.lost) return terminate()
        if (state === previous) return
        if (state.phase == BoardPhase.Ending && deadline == null) {
            deadline = worker.launch {
                delay(5_000)
                if (board.state.phase == BoardPhase.Ending) terminate()
            }
        } else if (state.phase != BoardPhase.Ending) {
            deadline?.cancel()
            deadline = null
        }
        changed(state)
    }

    // Never queue a full canvas per packet behind a busy UI thread.
    private fun changed(state: BoardState) {
        if (latest.getAndSet(state) == null) main.post {
            latest.getAndSet(null)?.let(publish)
        }
    }

    private fun terminate() {
        if (released) return
        board.detach(lost = true)
        val last = board.state
        close()
        changed(last)
    }

    fun close() {
        if (released) return
        released = true
        admitted.set(false)
        deadline?.cancel()
        board.clear()
        latest.set(null)
        runCatching { channel.unregisterObserver() }
        runCatching { channel.close() }
        runCatching { channel.dispose() }
    }
}
