package org.octopusgarage.meshtalk

internal const val BOARD_WIDTH = 1600
internal const val BOARD_HEIGHT = 900
internal const val BOARD_POINTS = 256
internal const val AUTHOR_MARKS = 128
private val boardId = Regex("[a-zA-Z0-9-]{1,64}")
private val inkColor = Regex("#[a-fA-F0-9]{6}")

internal data class BoardPoint(val x: Double, val y: Double)

internal data class BoardDrawing(
    val kind: String, val color: String, val width: Double, val points: List<BoardPoint>, val text: String? = null,
) {
    // Thin a full pen stroke at its least significant interior point.
    // A long gesture must keep its first point and continue following the finger.
    fun extend(end: BoardPoint): BoardDrawing {
        if (points.last() == end) return this
        if (points.size < BOARD_POINTS) return copy(points = points + end)
        val stroke = points.toMutableList().apply { add(end) }
        val thin = (1 until stroke.lastIndex).minBy { index ->
            val a = stroke[index - 1]
            val b = stroke[index]
            val c = stroke[index + 1]
            val area = kotlin.math.abs((b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x))
            // Prefer shorter spans when several segments are straight.
            area + 1e-6 * (kotlin.math.abs(c.x - a.x) + kotlin.math.abs(c.y - a.y))
        }
        stroke.removeAt(thin)
        return copy(points = stroke)
    }

    // Desktop renders user labels into an SVG before PNG export.
    fun valid(): Boolean {
        if (!inkColor.matches(color) || width !in 1.0..32.0) return false
        if (when (kind) {
            "pen" -> points.size !in 1..BOARD_POINTS
            "arrow" -> points.size != 2
            "text" -> points.size != 1 || text.isNullOrBlank() || text.length > 256 ||
                !text.codePoints().allMatch {
                    it == 9 || it == 10 || it == 13 || it in 32..0xd7ff || it in 0xe000..0xfffd || it in 0x10000..0x10ffff
                }
            else -> true
        }) return false
        return points.all { it.x in 0.0..BOARD_WIDTH.toDouble() && it.y in 0.0..BOARD_HEIGHT.toDouble() }
    }
}

internal data class BoardFrame(
    val kind: String, val board: String? = null, val drawing: BoardDrawing? = null,
    val order: Long? = null, val id: String? = null,
)

internal enum class BoardPhase { Offline, Ready, Inviting, Invited, Active, Ending, Ended }
internal data class BoardMark(val author: String, val order: Long, val drawing: BoardDrawing) {
    val id: String get() = "$author-$order"
}

internal data class BoardState(
    val phase: BoardPhase = BoardPhase.Offline, val id: String? = null, val available: Boolean = false,
    val marks: List<BoardMark> = emptyList(), val preview: BoardDrawing? = null, val lost: Boolean = false,
    val rejected: Boolean = false,
)

// One session per ordered channel. The media worker serializes sends,
// received frames and close. A stroke exists locally only after send accepts it.
internal class CallBoard(caller: Boolean, private val send: (BoardFrame) -> Boolean) {
    val local = if (caller) "caller" else "callee"
    private val remote = if (caller) "callee" else "caller"
    var state = BoardState()
        private set
    private var retired = false
    private var clock = 0L
    private var remoteOrder = 0L
    private var lastPreview: Long? = null
    private var lastReceived: Long? = null
    private var previewSent = false

    fun opened() {
        if (!retired) control("hello")
    }

    fun detach(lost: Boolean) {
        retired = true
        state = when (state.phase) {
            BoardPhase.Active, BoardPhase.Ending, BoardPhase.Ended -> state.copy(
                phase = BoardPhase.Ended, available = false, preview = null,
                lost = state.lost || lost && state.phase != BoardPhase.Ended,
            )
            else -> BoardState(lost = lost)
        }
    }

    fun clear() {
        retired = true
        state = BoardState()
    }

    private fun reset() {
        state = if (state.available) BoardState(BoardPhase.Ready, available = true) else BoardState()
    }

    private fun control(kind: String, id: String? = null, board: String? = state.id): Boolean {
        if (!retired && send(BoardFrame(kind, board, id = id))) return true
        detach(lost = true)
        return false
    }

    private fun start(id: String, phase: BoardPhase) {
        clock = 0
        remoteOrder = 0
        lastPreview = null
        lastReceived = null
        previewSent = false
        state = BoardState(phase, id, available = true)
    }

    fun invite(id: String) {
        if (state.phase != BoardPhase.Ready || !boardId.matches(id)) return
        start(id, BoardPhase.Inviting)
        control("invite")
    }

    fun accept() {
        if (state.phase == BoardPhase.Invited && control("accept")) state = state.copy(phase = BoardPhase.Active)
    }

    fun decline() {
        if ((state.phase == BoardPhase.Invited || state.phase == BoardPhase.Inviting) && control("decline")) reset()
    }

    fun end() {
        if (state.phase == BoardPhase.Active && control("end")) state = state.copy(phase = BoardPhase.Ending, preview = null)
    }

    fun dismiss() {
        if (state.phase == BoardPhase.Ended) reset()
    }

    private fun room(author: String) = state.marks.count { it.author == author } < AUTHOR_MARKS
    private fun add(mark: BoardMark) {
        val ordered = (state.marks + mark).sortedWith(compareBy({ it.order }, { it.author }))
        state = state.copy(marks = ordered, preview = state.preview.takeIf { mark.author == local })
    }

    fun commit(mark: BoardDrawing): Boolean {
        if (state.phase != BoardPhase.Active) return false
        if (!mark.valid() || !room(local) || !send(BoardFrame("add", state.id, mark, clock + 1))) {
            state = state.copy(rejected = true)
            preview(null, 0)
            return false
        }
        previewSent = false
        if (state.rejected) state = state.copy(rejected = false)
        add(BoardMark(local, ++clock, mark))
        return true
    }

    fun undo() {
        if (state.phase != BoardPhase.Active) return
        val mark = state.marks.lastOrNull { it.author == local } ?: return
        if (control("undo", id = mark.id)) state = state.copy(marks = state.marks - mark)
    }

    fun preview(mark: BoardDrawing?, now: Long) {
        if (state.phase != BoardPhase.Active) return
        if (mark == null) {
            if (previewSent && control("preview")) previewSent = false
        } else if (lastPreview?.let { now - it < 50 } != true && room(local) && mark.valid() &&
            send(BoardFrame("preview", state.id, mark))) {
            lastPreview = now
            previewSent = true
        }
    }

    fun receive(frame: BoardFrame, now: Long) {
        if (retired) return
        if (frame.kind == "hello") {
            if (!state.available) state = BoardState(BoardPhase.Ready, available = true)
            return
        }
        val id = frame.board ?: return
        if (!state.available || !boardId.matches(id)) return
        val phase = state.phase
        if (frame.kind == "invite") {
            if (phase == BoardPhase.Ready || phase == BoardPhase.Inviting && local == "callee") {
                start(id, BoardPhase.Invited)
            } else if (phase == BoardPhase.Ended) control("decline", board = id)
            return
        }
        if (id != state.id) return
        when (frame.kind) {
            "accept" -> if (phase == BoardPhase.Inviting) state = state.copy(phase = BoardPhase.Active)
            "decline" -> when (phase) {
                BoardPhase.Inviting, BoardPhase.Invited -> reset()
                BoardPhase.Active -> state = state.copy(phase = BoardPhase.Ended, preview = null)
                else -> Unit
            }
            "end-ack" -> if (phase == BoardPhase.Ending) state = state.copy(phase = BoardPhase.Ended)
        }
        if (phase != BoardPhase.Active && phase != BoardPhase.Ending) return
        when (frame.kind) {
            "end" -> {
                if (control("end-ack")) state = state.copy(phase = BoardPhase.Ended, preview = null)
            }
            "undo" -> {
                val mark = state.marks.lastOrNull { it.author == remote } ?: return
                if (frame.id == mark.id) state = state.copy(marks = state.marks - mark)
            }
            "preview" -> if (phase == BoardPhase.Active) {
                if (frame.drawing == null) state = state.copy(preview = null)
                else if (lastReceived?.let { now - it < 25 } != true && frame.drawing.valid()) {
                    lastReceived = now
                    state = state.copy(preview = frame.drawing)
                }
            }
            "add" -> {
                val order = frame.order ?: return
                val drawing = frame.drawing ?: return
                if (order <= remoteOrder || order > clock + 1 || !room(remote) || !drawing.valid()) return
                remoteOrder = order
                clock = maxOf(clock, order)
                add(BoardMark(remote, order, drawing))
            }
        }
    }
}
