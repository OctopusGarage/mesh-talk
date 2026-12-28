package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Draft
import uniffi.mesh_talk_mobile.PendingSend
import uniffi.mesh_talk_mobile.Protection

class ComposerTest {
    @Test fun reopeningAnUnconfirmedSendPreservesTheNextDraftEvenWhenBothTextsMatch() {
        val pending = PendingSend("id", "same", "reply", false, null)
        assertEquals(Composer(), Composer.open(Draft("same", "reply", "id", null, null), pending))
        val newer = Composer.open(Draft("same", "reply", null, null, null), pending)
        assertEquals(Composer("same", "reply"), newer)
        val active = PhoneState(sending = true, pendingSend = pending, composer = newer, changedDraft = true)
        assertTrue(active.editable)
        assertTrue(active.saveOnExit)
        assertFalse(active.copy(pendingSend = null).editable)
        assertEquals(newer, active.copy(sending = false, pendingSend = null).composer)
    }

    @Test fun protectedDraftKeepsItsModeWhileEditingAndDropsAuthorizationOnChange() {
        val mode = Protection.AUTHENTICATE
        val draft = Draft("private", "reply", "id", 90_000uL, mode)
        val restored = Composer.open(draft, null)
        assertEquals(mode, restored.protection)
        assertEquals(90_000uL, restored.submit(null).expiresAtMs)
        assertEquals(mode, restored.edit("revision").protection)
        assertEquals(mode, restored.reply(null).protection)
        assertSame(restored, restored.protect(mode))
        val changed = restored.protect(Protection.CLICK)
        assertNull(changed.requestId)
        assertNull(changed.expiresAtMs)
        assertNull(changed.protect(null).protection)
        assertEquals(Composer(), restored.accept(restored))
    }

    @Test fun lifetimeIsFrozenOnFirstSubmissionUntilTheTextOrReplyChanges() {
        val first = Composer("你好", "previous").submit(60_000uL, 1000L)
        assertEquals(61_000uL, first.expiresAtMs)
        assertEquals(first, first.submit(null, 40_000L))
        assertEquals(61_000uL, first.deadline(300_000uL, 40_000L))
        assertEquals(340_000uL, first.edit("later").submit(300_000uL, 40_000L).expiresAtMs)
        assertNull(first.reply(null).expiresAtMs)
        assertNull(Composer("kept").submit().submit(60_000uL).expiresAtMs)
        assertTrue(first.expired(61_000L))
        assertFalse(first.expired(60_999L))
        val pending = PendingSend(first.requestId!!, first.text, first.replyTo, false, first.expiresAtMs)
        assertFalse(pending.expired(60_999L))
        assertTrue(pending.expired(61_000L))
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
