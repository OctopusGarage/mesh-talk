package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class LiveMessagingTest {
    @Test fun onlyTheForegroundRequestCanKeepOneParticipantOnline() {
        val gate = LiveConsent()
        assertFalse(gate.covered)
        assertFalse(gate.cover())
        val old = gate.request()
        assertFalse(gate.cover())
        gate.clear()
        val current = gate.request()
        assertFalse(gate.promote(old))
        assertFalse(gate.ready)
        assertTrue(gate.promote(current))
        assertTrue(gate.cover())
        assertTrue(gate.covered)
        assertFalse(gate.stop(old))
        assertTrue(gate.covered)
        assertTrue(gate.stop(current))
        assertFalse(gate.ready)
        assertFalse(gate.covered)
    }

    @Test fun leavingDuringVerificationInvalidatesThatResultEvenForTheSameUser() {
        val gate = LiveConsent()
        assertTrue(gate.promote(gate.request()))
        assertTrue(gate.cover())
        val stale = checkNotNull(gate.verify())
        assertNull(gate.verify())
        gate.cover()
        assertFalse(gate.complete(stale, true))
        assertTrue(gate.covered)
        assertFalse(gate.complete(checkNotNull(gate.verify()), false))
        assertTrue(gate.covered)
        val replaced = checkNotNull(gate.verify())
        gate.clear()
        assertTrue(gate.promote(gate.request()))
        assertTrue(gate.cover())
        assertFalse(gate.complete(replaced, true))
        assertTrue(gate.complete(checkNotNull(gate.verify()), true))
        assertFalse(gate.covered)
        assertTrue(gate.ready)
        assertNull(gate.verify())
    }

    @Test fun noVerificationResultSurvivesASecondDeparture() {
        val gate = LiveConsent()
        gate.promote(gate.request())
        gate.cover()
        val first = checkNotNull(gate.verify())
        assertTrue(gate.verifying(first))
        gate.cover()
        assertFalse(gate.verifying(first))
        val retry = checkNotNull(gate.verify())
        assertFalse(gate.complete(first, true))
        assertTrue(gate.verifying(retry))
        assertTrue(gate.complete(retry, true))
        assertFalse(gate.verifying(retry))
    }

    @Test fun onlyOneUnambiguousStillUnreadChatCanOpenOnce() {
        val batch = AlertBatch()
        batch.update(listOf("a"), listOf("a"), null)
        val first = batch.ticket(100)
        assertNull(batch.take("untrusted", 101))
        assertEquals("a", batch.take(first, 101))
        assertNull(batch.take(first, 102))
        val expired = batch.ticket(100)
        assertNull(batch.take(expired, 60_100))
        val replaced = batch.ticket(200)
        batch.update(listOf("b"), listOf("a", "b"), null)
        val multiple = batch.ticket(210)
        assertNull(batch.take(replaced, 211))
        batch.update(emptyList(), listOf("b"), null)
        assertNull(batch.take(multiple, 212))
        val noLongerUnread = batch.ticket(220)
        batch.update(emptyList(), emptyList(), null)
        assertNull(batch.take(noLongerUnread, 221))
    }
}
