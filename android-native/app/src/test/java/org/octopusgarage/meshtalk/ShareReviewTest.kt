package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.PhoneIdentity

class ShareReviewTest {
    private val target = ForwardRecipient("friend", "A")
    private fun identity(account: String = "me", device: String = "phone") =
        PhoneIdentity("Mobile", null, account, device, false, false, false, noOfficeAccess())

    @Test fun confirmationBelongsToThisPhoneAndCanOnlyBeUsedOnce() {
        val pending = ShareReview(ShareInput.Text("Example"))
        val review = pending.choose(identity(), target, "A")
        assertFalse(pending.canSend(identity()))
        assertTrue(review.canSend(identity()))
        assertFalse(review.canSend(identity("someone")))
        assertFalse(review.canSend(identity(device = "laptop")))
        assertFalse(review.copy(busy = true).canSend(identity()))
        assertFalse(review.copy(result = R.string.file_queued).canSend(identity()))
        assertEquals(target.id, review.target!!.conversation)
    }
}
