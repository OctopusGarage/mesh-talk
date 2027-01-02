package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class CallBoardTest {
    private val pen = BoardDrawing("pen", "#1A2b3c", 4.0, listOf(BoardPoint(123.5, 42.0)))
    private val attempts = mutableListOf<BoardFrame>()
    private var congested = false
    private fun connected(caller: Boolean = true) = CallBoard(caller) {
        if (congested) false else attempts.add(it)
    }.apply {
        opened()
        assertEquals("hello", attempts.last().kind)
        receive(BoardFrame("invite", "skip"), 0)
        assertEquals(BoardPhase.Offline, state.phase)
        receive(BoardFrame("hello"), 0)
    }
    private fun active() = connected().apply {
        invite("live")
        assertFalse(commit(pen))
        receive(BoardFrame("accept", "live"), 0)
        assertEquals(BoardPhase.Active, state.phase)
    }

    @Test fun bothSidesInviteButOnlyCallerWins() {
        val a = connected()
        val b = connected(false)
        a.invite("one")
        b.invite("two")
        a.receive(BoardFrame("invite", "two"), 0)
        b.receive(BoardFrame("invite", "one"), 0)
        assertEquals("one", a.state.id)
        assertEquals("one", b.state.id)
        assertEquals(BoardPhase.Inviting, a.state.phase)
        assertEquals(BoardPhase.Invited, b.state.phase)
        b.accept()
        assertEquals(BoardPhase.Active, b.state.phase)
        a.receive(attempts.last(), 0)
        assertTrue(a.commit(pen))
        b.receive(attempts.last(), 0)
        assertEquals(a.state.marks, b.state.marks)
        a.receive(BoardFrame("decline", "old"), 0)
        assertEquals(BoardPhase.Active, a.state.phase)
        b.receive(BoardFrame("decline", "one"), 0)
        assertEquals(BoardPhase.Ended, b.state.phase)
        b.receive(BoardFrame("invite", "next"), 0)
        assertEquals(BoardFrame("decline", "next"), attempts.last())
        b.dismiss()
        b.receive(BoardFrame("invite", "next"), 0)
        b.decline()
        assertEquals(BoardPhase.Ready, b.state.phase)
        assertTrue(b.state.marks.isEmpty())
    }

    @Test fun concurrentEditsHaveDeterministicOrderAndAuthorSpecificUndo() {
        val session = active()
        val peer = BoardFrame("add", "live", drawing = pen, order = 1)
        session.receive(peer.copy(order = 3), 0)
        session.receive(peer.copy(board = "other"), 0)
        assertTrue(session.state.marks.isEmpty())
        assertTrue(session.commit(pen))
        session.receive(peer, 0)
        session.receive(peer, 0)
        session.receive(BoardFrame("undo", "live", id = "caller-1"), 0)
        assertEquals(listOf("callee-1", "caller-1"), session.state.marks.map { it.id })
        session.undo()
        assertEquals("caller-1", attempts.last().id)
        session.receive(peer.copy(order = 2), 0)
        session.receive(BoardFrame("undo", "live", id = "callee-1"), 0)
        assertEquals(2, session.state.marks.size)
        session.receive(BoardFrame("undo", "live", id = "callee-2"), 0)
        session.receive(peer.copy(order = 2), 0)
        assertEquals(1, session.state.marks.size)
        assertTrue(session.commit(pen))
        assertEquals(3L, attempts.last().order)
    }

    @Test fun closeAndEndPreserveOnlyCommittedStrokesUntilExplicitDiscard() {
        val session = active()
        assertTrue(session.commit(pen))
        session.end()
        assertFalse(session.commit(pen))
        session.receive(BoardFrame("add", "live", drawing = pen, order = 2), 0)
        session.receive(BoardFrame("end-ack", "live"), 0)
        session.receive(BoardFrame("add", "live", drawing = pen, order = 3), 0)
        assertEquals(2, session.state.marks.size)
        assertEquals(BoardPhase.Ended, session.state.phase)
        session.detach(lost = false)
        assertFalse(session.state.available)
        assertEquals(2, session.state.marks.size)
        session.dismiss()
        assertEquals(BoardPhase.Offline, session.state.phase)
        assertTrue(session.state.marks.isEmpty())
        val interrupted = active()
        interrupted.commit(pen)
        interrupted.detach(lost = true)
        assertTrue(interrupted.state.lost)
        assertEquals(1, interrupted.state.marks.size)
        interrupted.clear()
        assertTrue(interrupted.state.marks.isEmpty())
        assertNull(interrupted.state.id)
    }

    @Test fun longStrokesKeepRecentTurnsWithoutExceedingTheWireBudget() {
        var line = pen.copy(points = listOf(BoardPoint(0.0, 0.0)))
        for (index in 1..1200) {
            val end = BoardPoint(index.toDouble(), (index % 20).toDouble())
            line = line.extend(end)
            assertTrue(line.valid())
            assertSame(line, line.extend(end))
        }
        assertEquals(BoardPoint(0.0, 0.0), line.points.first())
        assertEquals(1200.0, line.points.last().x, 0.0)
        assertTrue(line.points.any { it.x in 1050.0..1100.0 })
    }

    @Test fun invalidDrawingsAndFloodsAreBounded() {
        val session = active()
        val text = pen.copy(kind = "text", text = "你好 👋")
        assertTrue(session.commit(text))
        for (invalid in listOf(
            pen.copy(color = "blue"), pen.copy(width = Double.NaN), pen.copy(kind = "arrow"),
            pen.copy(points = List(257) { pen.points.first() }), pen.copy(width = 33.0),
            pen.copy(points = listOf(BoardPoint(-1.0, 0.0))), pen.copy(points = listOf(BoardPoint(0.0, 901.0))),
            text.copy(text = "\u0000"), text.copy(text = "\uD800"), text.copy(text = "x".repeat(257)),
        )) {
            assertFalse(session.commit(invalid))
            session.receive(BoardFrame("add", "live", drawing = invalid, order = 1), 0)
        }
        assertEquals(1, session.state.marks.size)
        repeat(127) { assertTrue(session.commit(pen)) }
        assertFalse(session.commit(pen))
        session.undo()
        assertTrue(session.commit(pen))
    }

    @Test fun previewsAreThrottledAndCongestedControlRetiresOnlyTheBoard() {
        val session = active()
        val start = attempts.size
        session.preview(pen, 0)
        session.preview(pen, 49)
        assertEquals(start + 1, attempts.size)
        session.preview(pen, 50)
        session.preview(null, 51)
        assertNull(attempts.last().drawing)
        val preview = BoardFrame("preview", "live", drawing = pen)
        session.receive(preview, 0)
        session.receive(preview.copy(drawing = pen.copy(width = 5.0)), 24)
        assertEquals(pen, session.state.preview)
        session.receive(preview.copy(drawing = null), 25)
        assertNull(session.state.preview)
        congested = true
        assertFalse(session.commit(pen))
        assertEquals(BoardPhase.Active, session.state.phase)
        assertTrue(session.state.rejected)
        assertTrue(session.state.marks.isEmpty())
        congested = false
        assertTrue(session.commit(pen))
        assertFalse(session.state.rejected)
        assertEquals(1L, attempts.last().order)
        congested = true
        session.end()
        assertEquals(BoardPhase.Ended, session.state.phase)
        assertTrue(session.state.lost)
    }
}
