package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.ForwardOutcome

class ForwardingTest {
    @Test fun aMergedSelectionCompletesAsOneRecordAndFreezesItsModeOnSubmission() {
        val plan = ForwardPlan("group", null, setOf("a", "b"), ForwardRecipient("bob", "Bob"))
        val merged = plan.chooseMerged(true).ready("first")
        assertTrue(merged.request!!.merged)
        assertSame(merged, merged.chooseMerged(false))
        assertSame(merged, merged.ready("other"))
        assertTrue(merged.finished(ForwardOutcome(1u, 0u, 0u)))
        assertFalse(merged.finished(ForwardOutcome(0u, 1u, 0u)))
        assertFalse(plan.copy(ids = setOf("a")).chooseMerged(true).merged)
    }

    @Test fun changingTheDestinationListDropsIncompatiblePageCursors() {
        val first = ForwardCursor(ForwardList.GROUPS)
        val second = first.next("a")
        val third = second.next("b")
        assertEquals("b", third.after)
        assertEquals(second, third.back())
        assertEquals(first, second.back())
        assertEquals(first, first.back())
        assertEquals(ForwardCursor(ForwardList.NEARBY), third.select(ForwardList.NEARBY))
        assertEquals(third, third.select(ForwardList.GROUPS))
    }

    @Test fun retryKeepsTheOriginalIdentityAndDoesNotDropMissingMessages() {
        val target = ForwardRecipient("account", "Bob")
        val plan = ForwardPlan("group", "anchor", setOf("a", "b"), target)
        assertFalse(plan.canSubmit(setOf("b")))
        assertTrue(plan.canSubmit(setOf("c", "b", "a")))
        val admitted = plan.ready("first")
        assertSame(admitted, admitted.ready("another"))
        assertEquals("first", admitted.request!!.operationId)
        assertEquals(listOf("a", "b"), admitted.request!!.messageIds)
        assertEquals(target.id, admitted.request!!.destination)
        assertFalse(admitted.finished(ForwardOutcome(1u, 1u, 0u)))
        assertFalse(admitted.finished(ForwardOutcome(1u, 0u, 1u)))
        assertFalse(admitted.finished(null))
        assertTrue(admitted.finished(ForwardOutcome(2u, 0u, 0u)))
    }
}
