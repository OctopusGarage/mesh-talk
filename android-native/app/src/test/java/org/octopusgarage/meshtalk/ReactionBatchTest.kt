package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.ReactionCount
import uniffi.mesh_talk_mobile.ReactionCounts

class ReactionBatchTest {
    @Test fun preparationDoesNotPublishPartialCountsOrTreatAnEmptyFirstTurnAsComplete() {
        val scope = listOf("a", "b")
        val initial = ReactionBatch().append(ReactionCounts(listOf("👍"), emptyList(), "p:1", true), scope)
        assertFalse(initial.complete)
        val a = ReactionCount("a", "👍", 1uL, true)
        val b = ReactionCount("b", "👍", 1uL, false)
        val page = initial.append(ReactionCounts(emptyList(), listOf(a), "next", false), scope)
        val done = page.append(ReactionCounts(emptyList(), listOf(b), null, false), scope)
        assertTrue(done.complete)
        assertEquals(listOf(a), done.byMessage["a"])
        assertEquals(listOf(b), done.byMessage["b"])
        assertTrue(runCatching {
            page.append(ReactionCounts(emptyList(), listOf(a), null, false), scope)
        }.isFailure)
        assertTrue(runCatching {
            initial.append(ReactionCounts(emptyList(), listOf(b), "next", true), scope)
        }.isFailure)
        assertTrue(runCatching {
            initial.append(ReactionCounts(emptyList(), listOf(b), null, false), listOf("a"))
        }.isFailure)
    }
}
