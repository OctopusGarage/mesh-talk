package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Draft
import uniffi.mesh_talk_mobile.PendingSend

class ComposerTest {
    @Test fun reopeningAnUnconfirmedSendPreservesTheNextDraftEvenWhenBothTextsMatch() {
        val pending = PendingSend("id", "same", "reply", false)
        assertEquals(Composer(), Composer.open(Draft("same", "reply", "id"), pending))
        val newer = Composer.open(Draft("same", "reply", null), pending)
        assertEquals(Composer("same", "reply"), newer)
        val active = PhoneState(sending = true, pendingSend = pending, composer = newer, changedDraft = true)
        assertTrue(active.editable)
        assertTrue(active.saveOnExit)
        assertFalse(active.copy(pendingSend = null).editable)
        assertEquals(newer, active.copy(sending = false, pendingSend = null).composer)
    }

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
