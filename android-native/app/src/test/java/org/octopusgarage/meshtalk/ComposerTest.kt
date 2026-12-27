package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class ComposerTest {
    @Test fun retryPreservesIdentityAndSuccessConsumesOnlyTheSubmittedText() {
        val submitted = Composer(text = "hello", replyTo = "reply").submit()
        assertEquals(64, submitted.requestId!!.length)
        assertEquals(submitted, submitted.submit())
        val edited = submitted.edit("next")
        assertNull(edited.requestId)
        assertEquals(edited, edited.accept(submitted))
        assertEquals(Composer(), submitted.accept(submitted))
        assertNotEquals(submitted.requestId, edited.edit("hello").submit().requestId)
    }

    @Test fun targetChangeInvalidatesTheRequestEvenWithTheSameText() {
        val first = Composer(text = "hello").submit()
        assertNull(first.reply("other").requestId)
        assertEquals(first, first.edit("hello"))
    }

    @Test fun boundIsInUtf8Bytes() {
        assertTrue(Composer(text = "界".repeat(2700)).valid)
        assertFalse(Composer(text = "界".repeat(2800)).valid)
        assertFalse(Composer(text = "   ").valid)
    }
}
