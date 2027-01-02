package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class CallAudioRouteTest {
    private val speaker = CallOutput(2, 2, "Speaker")
    private val headset = CallOutput(7, 7, "Headset")
    private val options = listOf(speaker, headset)

    @Test fun selectingAnOutputWaitsForTheSystemAndRetiresStaleRequests() {
        val state = RouteSelection()
        state.observe(options, speaker)
        val first = checkNotNull(state.request(headset))
        assertEquals(speaker, state.value.active)
        assertEquals(headset, state.value.pending)
        state.observe(options, speaker)
        assertEquals(headset, state.value.pending)
        state.observe(options, headset)
        assertNull(state.value.pending)
        assertEquals(headset, state.value.active)
        val second = checkNotNull(state.request(speaker))
        assertFalse(state.expire(first))
        assertTrue(state.expire(second))
        assertTrue(state.value.unavailable)
        assertNull(state.value.pending)
        assertEquals(headset, state.value.active)
    }

    @Test fun aRemovedOrRenamedOutputIsNeverRetargetedByAnOldTap() {
        val state = RouteSelection()
        state.observe(options, speaker)
        state.request(headset)
        val replacement = headset.copy(name = "Other")
        state.observe(listOf(speaker, replacement), speaker)
        assertNull(state.value.pending)
        assertTrue(state.value.unavailable)
        assertNull(state.request(headset))
        assertNotNull(state.request(replacement))
        state.reject()
        assertTrue(state.value.unavailable)
        assertNull(state.value.pending)
        assertEquals(speaker, state.value.active)
        state.automatic()
        assertFalse(state.value.unavailable)
        assertNull(state.value.preferred)
    }

    @Test fun switchingBackToDefaultCancelsARequestEvenWhenTheActiveOutputIsUnchanged() {
        val state = RouteSelection()
        state.observe(options, speaker)
        val key = checkNotNull(state.request(headset))
        state.automatic()
        assertFalse(state.expire(key))
        assertEquals(speaker, state.value.active)
        assertNull(state.value.preferred)
        assertNull(state.value.pending)
        state.observe(emptyList(), null)
        assertFalse(state.value.unavailable)
        assertNull(state.value.active)
    }
}
