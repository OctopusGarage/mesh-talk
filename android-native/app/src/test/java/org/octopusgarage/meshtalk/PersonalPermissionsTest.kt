package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.*

class PersonalPermissionsTest {
    private val alice = ContactAccess("aa", "Alice", ReplyAccess.MANUAL, true)
    private val ben = ContactAccess("bb", "Ben", ReplyAccess.INITIATED, false)
    private val state = PersonalPolicy("me", "phone", true, listOf(alice, ben))

    @Test fun aBlockWinsOverBothGrantTypesAndDoesNotForgetThem() {
        assertEquals(R.string.privacy_blocked, alice.status)
        assertEquals(R.string.privacy_blocked, ben.copy(blocked = true).status)
        assertEquals(R.string.privacy_initiated, ben.status)
        assertEquals(R.string.privacy_manual, alice.copy(blocked = false).status)
        assertTrue(alice.canEditReply(false))
        assertFalse(alice.copy(reply = null).canEditReply(true))
        assertFalse(ben.copy(reply = null).canEditReply(false))
        assertTrue(ben.copy(reply = null).canEditReply(true))
    }

    @Test fun aReviewRetainsOnlyTheSelectedAccountAndCurrentRule() {
        val global = state.review(null)
        assertEquals("me", global.accountId)
        assertEquals("phone", global.deviceId)
        assertTrue(global.approvedOnly)
        assertNull(global.contact)
        assertEquals(ben, state.review("bb").contact)
        val fresh = requireNotNull(state.review("cc").contact)
        assertEquals("cc", fresh.accountId)
        assertNull(fresh.reply)
        assertFalse(fresh.blocked)
        assertNotEquals(global, state.copy(deviceId = "other").review(null))
        assertNotEquals(state.review("aa"), state.copy(rules = emptyList()).review("aa"))
    }
}
