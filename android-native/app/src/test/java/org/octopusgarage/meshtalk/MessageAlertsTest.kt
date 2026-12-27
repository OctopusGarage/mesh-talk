package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class MessageAlertsTest {
    @Test fun onlyFreshUnreadOutsideTheOpenChatCanPost() {
        val batch = AlertBatch()
        assertEquals(AlertAction.Keep, batch.update(listOf("alice"), listOf("alice"), "alice"))
        assertEquals(AlertAction.Keep, batch.update(emptyList(), listOf("alice"), null))
        assertEquals(AlertAction.Keep, batch.update(listOf("expired"), emptyList(), null))
        assertEquals(AlertAction.Post, batch.update(listOf("alice", "team"), listOf("alice", "team"), "alice"))
        assertEquals(AlertAction.Keep, batch.update(emptyList(), listOf("team"), null))
        assertEquals(AlertAction.Clear, batch.update(emptyList(), listOf("alice"), null))
        assertEquals(AlertAction.Keep, batch.update(emptyList(), listOf("team"), null))
    }

    @Test fun openingOneChatKeepsAnUnrelatedNotificationUntilItsLastUnreadGoesAway() {
        val batch = AlertBatch()
        assertEquals(AlertAction.Post, batch.update(listOf("a", "b"), listOf("a", "b"), null))
        assertEquals(AlertAction.Keep, batch.update(emptyList(), listOf("a", "b"), "b"))
        assertEquals(AlertAction.Clear, batch.update(emptyList(), listOf("b"), "a"))
        assertEquals(AlertAction.Keep, batch.update(emptyList(), listOf("b"), null))
    }

    @Test fun aRetiredPermissionResultCannotEnableTheNextNetworkOrAccount() {
        val gate = AlertConsent()
        val ticket = gate.begin()
        assertTrue(gate.waiting(ticket))
        gate.reset()
        val next = gate.begin()
        assertFalse(gate.waiting(ticket))
        assertTrue(gate.waiting(next))
        gate.finish(next, false)
        assertEquals(AlertMode.Blocked, gate.mode)
        gate.finish(ticket, true)
        assertEquals(AlertMode.Blocked, gate.mode)
        gate.finish(gate.begin(), true)
        assertEquals(AlertMode.Enabled, gate.mode)
        gate.reset()
        assertEquals(AlertMode.Off, gate.mode)
    }
}
