package org.octopusgarage.meshtalk

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class FileBatchTest {
    private val items = listOf(DocumentInfo("notes", 9), DocumentInfo("notes", null), DocumentInfo("photo", 20))

    @Test fun checksTheWholeSelectionBeforeAdmittingAnyDocument() {
        assertTrue(FileBatch(items).valid)
        assertFalse(FileBatch(items + DocumentInfo("bad", 0)).valid)
        assertFalse(FileBatch(items + DocumentInfo("bad", -1)).valid)
        assertFalse(FileBatch(items + DocumentInfo("large", MAX_ATTACHMENT_BYTES + 1)).valid)
        assertFalse(validSelection(listOf(1, 2, 1)) { true })
        assertFalse(validSelection(listOf(1, 2)) { it < 2 })
        assertTrue(validSelection((1..16).toList()) { true })
        assertFalse(validSelection((1..17).toList()) { true })
    }

    @Test fun pauseFinishesTheCurrentFileAndContinuesFromTheNextWithoutRepeatingNames() = runBlocking {
        val queue = FileBatch(items)
        val started = mutableListOf<Int>()
        queue.send { slot, _ ->
            started.add(slot)
            queue.pause()
            R.string.file_queued
        }
        assertEquals(listOf(0), started)
        assertFalse(queue.complete)
        queue.send { slot, _ -> started.add(slot); R.string.file_group_pending }
        assertTrue(queue.complete)
        queue.send { _, _ -> error("a completed batch is single-use") }
        assertEquals(listOf(0, 1, 2), started)
        assertEquals(listOf(R.string.file_queued, R.string.file_group_pending, R.string.file_group_pending),
            queue.receipts)
    }

    @Test fun ambiguousOrRejectedAdmissionStopsAndCannotBeAutomaticallyReplayed() = runBlocking {
        for (outcome in listOf(R.string.file_interrupted, R.string.file_not_sent)) {
            val queue = FileBatch(items)
            queue.send { slot, _ ->
                check(slot == 0)
                if (outcome == R.string.file_interrupted) throw java.io.IOException()
                outcome
            }
            assertEquals(listOf(outcome), queue.receipts)
            val resumed = mutableListOf<Int>()
            queue.send { slot, _ -> resumed.add(slot); R.string.file_queued }
            assertEquals(listOf(1, 2), resumed)
        }
    }

    @Test fun retirementStopsTheQueueBeforeTheNextProviderIsOpened() = runBlocking {
        val queue = FileBatch(items)
        try {
            queue.send { _, _ -> throw CancellationException() }
            fail("must propagate cancellation")
        } catch (_: CancellationException) {
            assertTrue(queue.receipts.isEmpty())
        }
    }
}
