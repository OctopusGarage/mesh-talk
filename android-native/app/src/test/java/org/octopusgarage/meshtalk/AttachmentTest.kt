package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.PhoneIdentity

class AttachmentTest {
    @Test fun protectedSelectionIsLimitedToOneOutgoingImageWithinTheSmallerBound() {
        val target = AttachmentTarget("a", "d", "peer", "Alice")
        val mode = uniffi.mesh_talk_mobile.Protection.AUTHENTICATE
        val photo = AttachmentView(target, selected = true, media = true, protection = mode)
        assertTrue(photo.canConfirm)
        assertTrue(photo.copy(bytes = 16L * 1024 * 1024).canConfirm)
        assertFalse(photo.copy(bytes = 16L * 1024 * 1024 + 1).canConfirm)
        assertFalse(photo.copy(media = false).canConfirm)
        assertFalse(photo.copy(target = target.copy(message = "file")).canConfirm)
        assertTrue(photo.copy(protection = null, bytes = MAX_ATTACHMENT_BYTES).canConfirm)
    }

    @Test fun providerNamesCannotAddDirectoriesOrHideTheExtension() {
        assertEquals("report.pdf", documentName("../phone\\report\u202e.\u2066pdf\n"))
        assertEquals("照片.png", documentName(" 照片.png "))
        assertEquals("attachment", documentName(".."))
        assertEquals("attachment", documentName(null))
        assertEquals("a".repeat(255), documentName("a".repeat(255)))
        assertEquals("attachment", documentName("图".repeat(86)))
    }

    @Test fun packsAreOnlyAvailableForUnprotectedChatComposition() {
        val target = AttachmentTarget("a", "d", "peer", "Alice")
        val page = AttachmentView(target)
        assertTrue(page.canUsePacks)
        assertFalse(page.copy(protection = uniffi.mesh_talk_mobile.Protection.AUTHENTICATE).canUsePacks)
        assertFalse(page.copy(selected = true).canUsePacks)
        assertFalse(page.copy(target = target.copy(message = "file")).canUsePacks)
        assertFalse(page.copy(result = R.string.file_queued).canUsePacks)
    }

    @Test fun grantsAreBoundToBothIdentitiesAndTheSizeLimitIsInclusive() {
        val target = AttachmentTarget("a", "d", "peer", "Alice")
        fun identity(account: String, device: String) =
            PhoneIdentity("Phone", null, account, device, false, false, false, noOfficeAccess())
        assertTrue(target.matches(identity("a", "d")))
        assertFalse(target.matches(identity("b", "d")))
        assertFalse(target.matches(identity("a", "other")))
        val page = AttachmentView(target)
        assertFalse(page.oversized)
        assertFalse(page.copy(bytes = MAX_ATTACHMENT_BYTES).oversized)
        assertTrue(page.copy(bytes = MAX_ATTACHMENT_BYTES + 1).oversized)
        assertTrue(page.copy(bytes = -1).oversized)
        assertFalse(page.canConfirm)
        assertFalse(page.copy(selected = true, bytes = 0).canConfirm)
        assertTrue(page.copy(selected = true).canConfirm)
        assertFalse(page.copy(target = target.copy(message = "file"), selected = true).canConfirm)
    }
}
