package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Message
import uniffi.mesh_talk_mobile.MessageWindow
import uniffi.mesh_talk_mobile.CallLine
import uniffi.mesh_talk_mobile.CallResult

class TimelineTest {
    @Test fun aContactReviewAlsoWorksForAnEmptyConversationAndBindsTheDeviceAndTail() {
        fun selection(timeline: Timeline, device: String = "a", peer: String = "alex", epoch: Long = 4) =
            timeline.contactSelection(epoch, "me", device, peer)
        // page() alone represents a missing jump target. A real empty
        // conversation has a successful window and no latest message.
        val empty = Timeline(page().copy(missing = false))
        val initial = requireNotNull(selection(empty))
        assertNull(initial.review.latestId)
        assertNull(selection(empty, peer = "me"))
        assertNull(selection(Timeline()))
        assertNull(selection(empty.copy(busy = true)))
        assertNull(selection(Timeline(page().copy(newer = true, missing = false))))
        assertNull(selection(Timeline(page().copy(missing = true))))
        assertNotEquals(initial, selection(empty, device = "b"))
        assertNotEquals(initial, selection(empty, peer = "other"))
        assertNotEquals(initial, selection(empty, epoch = 5))
        val chat = Timeline(page("first", "last"))
        val selected = requireNotNull(selection(chat))
        assertEquals("last", selected.review.latestId)
        assertNotEquals(selected, selection(Timeline(page("first", "new"))))
        assertNotEquals(selected, selection(Timeline(page("first", "last").copy(historyRevision = 9uL))))
    }

    @Test fun localRetentionHidesMessagesWithoutTurningThemIntoDisappearingMessages() {
        val initial = page("older", "newer", "both")
        val rows = initial.messages
        val local = rows[0].copy(retainedForMs = 400uL)
        assertTrue(local.copyable())
        val timeline = Timeline(initial.copy(messages = listOf(
            local, rows[1].copy(retainedForMs = 800uL),
            rows[2].copy(retainedForMs = 700uL, expiresInMs = 300uL),
        )), sampledAt = 100L)
        assertEquals(300L, timeline.nextExpiry(100))
        assertEquals(listOf("older", "newer"), timeline.visible(400).map { it.id })
        assertEquals(100L, timeline.nextExpiry(400))
        assertEquals(listOf("newer"), timeline.visible(500).map { it.id })
        assertTrue(timeline.visible(900).isEmpty())
        assertNull(timeline.nextExpiry(900))
    }

    @Test fun clearHistoryRequiresTheSameUnlockedProfileConversationAndLatestPage() {
        val end = page("first", "last")
        val shown = Timeline(end)
        val selected = requireNotNull(shown.clearRequest(8, "alice"))
        assertEquals("last", selected.latestId)
        assertEquals(selected, shown.copy(scrollRequest = 7).clearRequest(8, "alice"))
        assertNotEquals(selected, shown.clearRequest(9, "alice"))
        assertNotEquals(selected, shown.clearRequest(8, "other"))
        assertNotEquals(selected, Timeline(end.copy(historyRevision = 2uL)).clearRequest(8, "alice"))
        assertNotEquals(selected, Timeline(page("new")).clearRequest(8, "alice"))
        assertNull(shown.copy(busy = true).clearRequest(8, "alice"))
        assertNull(Timeline(end.copy(newer = true)).clearRequest(8, "alice"))
        assertNull(Timeline(page()).clearRequest(8, "alice"))
        assertNull(Timeline().clearRequest(8, "alice"))
    }

    @Test fun readVisibilityRequiresHalfOfTheRowOrHalfOfTheViewport() {
        assertFalse(readable(-100, 100, 0, 500))
        assertFalse(readable(-51, 100, 0, 500))
        assertTrue(readable(-50, 100, 0, 500))
        assertTrue(readable(450, 100, 0, 500))
        assertFalse(readable(451, 100, 0, 500))
        assertTrue(readable(-400, 1200, 0, 500))
        assertFalse(readable(0, 0, 0, 500))
        assertFalse(readable(0, 30, 0, 0))
    }

    @Test fun searchCursorUsesExactIdsAndRespectsTheEdges() {
        val start = MatchCursor(listOf("new", "middle", "old"))
        assertEquals("new", start.current)
        assertNull(start.move(-1))
        val second = requireNotNull(start.move(1))
        assertEquals("middle", second.current)
        val last = requireNotNull(second.move(1))
        assertNull(last.move(1))
        assertEquals(second, last.move(-1))
        assertNull(MatchCursor(emptyList()).current)
        assertNull(MatchCursor(emptyList()).move(1))
    }

    private fun page(vararg ids: String) = MessageWindow(
        ids.map { Message(null, it, "hello", false, 0uL, false, null, false, false, false, null, 0u, null, false, null, null) },
        emptyList(), false, false, ids.isEmpty(), 0uL,
    )

    @Test fun clipboardOnlyOffersOrdinaryRetainedText() {
        val row = page("one").messages.single()
        assertTrue(row.copyable())
        assertFalse(row.copy(protection = uniffi.mesh_talk_mobile.Protection.CLICK).copyable())
        assertFalse(row.copy(unavailable = true).copyable())
        assertFalse(row.copy(recalled = true).copyable())
        assertFalse(row.copy(expiresInMs = 100uL).copyable())
        assertFalse(row.copy(forwardedCount = 1u).copyable())
        assertFalse(row.copy(text = "").copyable())
    }

    @Test fun callLinesDoNotBecomeMessagesOrMoveSearchTargets() {
        val source = page("a", "b")
        val messages = source.messages.mapIndexed { index, message ->
            message.copy(sentAtMs = 10uL + index.toULong() * 10uL)
        }
        val call = CallLine("a", 10uL, true, false, CallResult.COMPLETED, 8uL)
        val rows = personalRows(messages, listOf(call, call.copy(callId = "b", startedMs = 21uL)))
        assertEquals(listOf("a", "call:a", "b", "call:b"), rows.map { it.key })
        assertEquals(messages, rows.filterIsInstance<PersonalRow.Chat>().map { it.message })
        assertEquals(listOf("call:a"), personalRows(emptyList(), listOf(call)).map { it.key })
        assertEquals(0uL, elapsedCallSeconds(99L, 98L))
        assertEquals(4uL, elapsedCallSeconds(501L, 5_500L))
    }

    @Test fun recallKeepsTheExactAnchorWhileLocalErasureMovesToItsNeighbor() {
        val start = Timeline(
            window = page("left", "chosen", "right"), anchor = "chosen",
            focus = "chosen", busy = true, sampledAt = 89,
        )
        val recalled = start.afterRecall("chosen")
        assertEquals("chosen", recalled.anchor)
        assertEquals("chosen", recalled.focus)
        assertFalse(recalled.busy)
        assertEquals(89L, recalled.sampledAt)
        val selected = recalled.messages[1]
        assertTrue(selected.unavailable && selected.recalled && selected.text.isEmpty())
        assertEquals("hello", recalled.messages[0].text)
        assertEquals("hello", recalled.messages[2].text)
        val local = start.afterErasing("chosen")
        assertEquals("right", local.anchor)
        assertNull(local.focus)
        assertEquals(start.scrollRequest + 1, local.scrollRequest)
        assertEquals(0, local.position())
        assertEquals(start.scrollRequest, start.afterErasing("left").scrollRequest)
        assertEquals(1, local.load { page("left", "right", "newer") }.position())
        assertEquals(89L, local.sampledAt)
        assertEquals(listOf("left", "right"), local.messages.map { it.id })
        assertEquals("hello", start.messages[1].text)
    }

    @Test fun offlineDeadlinesHideRowsImmediatelyAndScheduleOnlyTheNextChange() {
        val rows = page("a", "b", "c")
        val timed = rows.copy(messages = rows.messages.mapIndexed { i, m ->
            m.copy(expiresInMs = listOf(400uL, 100uL, null)[i])
        })
        val view = Timeline(window = timed, sampledAt = 50)
        assertEquals(100L, view.nextExpiry(50))
        assertEquals(listOf("a", "c"), view.visible(150).map { it.id })
        assertEquals(300L, view.nextExpiry(150))
        assertEquals(listOf("c"), view.visible(451).map { it.id })
        assertNull(view.nextExpiry(451))
        assertNull(Timeline(window = rows).nextExpiry(10))
    }

    @Test fun aSuccessfulSendFollowsTheNextLatestPageOnlyOnceAndLeavesAnchorsAlone() {
        val latest = Timeline(window = page("before"))
        val accepted = latest.afterSend()
        assertNull(accepted.position())
        val refreshed = accepted.load { page("before", "after") }
        assertEquals(0, refreshed.position())
        assertEquals(1L, refreshed.scrollRequest)
        assertEquals(1L, refreshed.load { page("before", "after", "next") }.scrollRequest)
        val jump = latest.load("before", true) { page("before", "after") }
        assertSame(jump, jump.afterSend())
        val turning = latest.copy(busy = true)
        assertSame(turning, turning.afterSend())
    }

    @Test fun exactJumpUsesReverseListPositionAndRefreshKeepsTheViewport() {
        val latest = Timeline(window = page("d", "e"))
        val earlier = latest.load("d") { page("b", "c", "d", "e") }
        assertNull(earlier.position())
        val jump = earlier.load("b", scroll = true) { page("a", "b", "c", "d") }
        assertEquals(2, jump.position())
        val updated = jump.load { id ->
            assertEquals("b", id)
            page("a", "b", "c", "d", "e")
        }
        assertEquals(jump.scrollRequest, updated.scrollRequest)
        val end = updated.load(null, scroll = true) { page("d", "e") }
        assertEquals(0, end.position())
        assertNull(end.anchor)
        assertNull(end.focus)
    }

    @Test fun missingQuoteRetainsTheCurrentPageAndAnExpiredAnchorDropsIt() {
        val before = Timeline(window = page("a", "b"), anchor = "a", busy = true)
        val absent = before.load("wrong", scroll = true) { page() }
        assertTrue(absent.missing)
        assertFalse(absent.busy)
        assertEquals(before.messages, absent.messages)
        val expired = absent.load { id -> if (id == null) page("b", "c") else page() }
        assertTrue(expired.missing)
        assertNull(expired.anchor)
        assertEquals(listOf("b", "c"), expired.messages.map { it.id })
    }

    @Test fun erasureDropsOnlyTheSelectedRowAndKeepsTheOriginalExpirySample() {
        val before = Timeline(page("first", "mid", "last"), anchor = "mid", focus = "mid", busy = true, sampledAt = 123)
        val after = before.afterErasing("mid")
        assertEquals(listOf("first", "last"), after.messages.map { it.id })
        assertEquals("last", after.anchor)
        assertEquals(123L, after.sampledAt)
        assertNull(after.focus)
        assertFalse(after.busy)
        assertEquals("mid", before.afterErasing("last").anchor)
        assertNull(Timeline(page("only"), anchor = "only").afterErasing("only").anchor)
    }
}
