package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class CallSelectionTest {
    @Test fun anEmptyFirstIceRoundWaitsForTheNetworkAndPublishesOnlyOnce() {
        val gate = LocalCallDescription()
        val empty = "v=0\r\n"
        val ready = empty + "a=candidate:fixture\r\n"
        assertNull(gate.applied { empty })
        assertNull(gate.gathering(true) { empty })
        assertNull(gate.gathering(false) { ready })
        assertNull(gate.candidate { ready })
        assertEquals(ready, gate.gathering(true) { ready })
        assertNull(gate.gathering(true) { error("duplicate publish") })
        assertTrue(gate.published)
    }

    @Test fun gatheringMayFinishBeforeLocalSetOrBeforeTheFirstCandidate() {
        val ready = "v=0\na=candidate:fixture\n"
        val early = LocalCallDescription()
        assertNull(early.gathering(true) { error("not applied") })
        assertEquals(ready, early.applied { ready })
        val late = LocalCallDescription()
        assertNull(late.applied { null })
        assertNull(late.gathering(true) { null })
        assertEquals(ready, late.candidate { ready })
    }

    @Test fun onlyTheFirstRingingDeviceCanAcquireMediaAndReceiveAnotherGrant() {
        val call = CallSelection("peer", "session", listOf("a", "b", "a", "c"))
        assertNull(call.pick("intruder"))
        assertFalse(call.accepts("other", "a", "session"))
        assertFalse(call.accepts("peer", "a", "earlier"))
        assertTrue(call.accepts("peer", "a", "session"))
        assertEquals(setOf("b", "c"), call.pick("a"))
        assertFalse(call.accepts("peer", "b", "session"))
        assertNull(call.pick("b"))
        assertEquals(emptySet<String>(), call.pick("a"))
        assertEquals("a", call.winner)
        assertFalse(call.finish("c"))
        assertTrue(call.finish("a"))
    }

    @Test fun oneBusyDeviceLeavesItsSiblingsRingingAndAnAcknowledgementStopsRetries() {
        val call = CallSelection("peer", "session", listOf("a", "b", "c"))
        assertFalse(call.finish("a"))
        assertFalse(call.finish("a"))
        assertEquals(setOf("b", "c"), call.unconfirmed)
        assertTrue(call.acknowledge("b"))
        assertFalse(call.acknowledge("b"))
        assertFalse(call.acknowledge("a"))
        assertEquals(setOf("c"), call.unconfirmed)
        assertEquals(setOf("b"), call.pick("c"))
        assertTrue(call.unconfirmed.isEmpty())
    }

    @Test fun admissionIsBoundedAndAReplayCannotRingAfterAnEarlyHangup() {
        val call = CallSelection("peer", "id", (1..256).map { it.toString() })
        assertEquals(64, call.targets.size)
        val recent = RecentCalls()
        recent.retire("device", "id", 100)
        assertTrue(recent.contains("device", "id", 200))
        assertFalse(recent.contains("sibling", "id", 200))
        assertFalse(recent.contains("device", "id", 60_101))
        for (n in 1..200) recent.retire("d", n.toString(), 1000)
        assertFalse(recent.contains("d", "1", 1001))
        assertTrue(recent.contains("d", "200", 1001))
    }
}
