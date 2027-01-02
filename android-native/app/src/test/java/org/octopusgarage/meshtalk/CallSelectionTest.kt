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

    @Test fun aRelaySnapshotNeedsAnApprovedDeadlineAndAnActualRelayCandidate() {
        val direct = "v=0\r\na=candidate:1 1 udp 10 192.0.2.1 6000 typ host\r\n"
        val relay = direct + "a=candidate:2 1 udp 12 192.0.2.2 6010 typ relay raddr 0.0.0.0 rport 0\r\n"
        val gate = LocalCallDescription()
        assertNull(gate.applied { relay })
        assertNull(gate.candidate { relay })
        assertNull(gate.relayDeadline { direct })
        assertNull(gate.candidate { direct + "a=other:1 typ relay\r\n" })
        assertNull(gate.candidate { direct + "a=candidate:x typ relay-x\r\n" })
        assertEquals(relay, gate.candidate { relay })
        assertNull(gate.gathering(true) { error("duplicate relay") })
        val slow = LocalCallDescription()
        assertNull(slow.relayDeadline { error("not applied") })
        assertEquals(relay, slow.applied { relay })
        val directOnly = LocalCallDescription()
        assertNull(directOnly.applied { direct })
        assertNull(directOnly.relayDeadline { direct })
        assertEquals(direct, directOnly.gathering(true) { direct })
    }

    @Test fun initialHostOnlyRoundCannotExcludeALateSiteRelay() {
        val direct = "v=0\r\na=candidate:1 1 udp 10 192.0.2.1 6000 typ host\r\n"
        val relay = direct + "a=candidate:2 1 udp 12 192.0.2.2 6010 typ relay\r\n"
        val slow = LocalCallDescription()
        assertNull(slow.gathering(true) { direct })
        assertNull(slow.applied(expectRelay = true) { direct })
        assertNull(slow.candidate { direct })
        assertEquals(relay, slow.candidate { relay })
        assertNull(slow.relayDeadline { error("second publication") })
        val missing = LocalCallDescription()
        assertNull(missing.applied(expectRelay = true) { direct })
        assertNull(missing.gathering(true) { direct })
        assertEquals(direct, missing.relayDeadline { direct })
        val cold = LocalCallDescription()
        assertNull(cold.applied(expectRelay = true) { direct })
        assertNull(cold.gathering(true) { direct })
        assertNull(cold.gathering(false) { direct })
        assertNull(cold.relayDeadline { direct })
        assertEquals(direct, cold.gathering(true) { direct })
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
