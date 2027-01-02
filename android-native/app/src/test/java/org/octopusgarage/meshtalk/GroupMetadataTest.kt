package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.GroupField
import uniffi.mesh_talk_mobile.GroupMetadata
import uniffi.mesh_talk_mobile.GroupMetadataValue

class GroupMetadataTest {
    private val version = GroupMetadataValue("revision", "notice", "alice", 1uL)
    private val info = GroupMetadata("group", "owner", "device", true, false, null, false,
        version, false, emptyList())

    @Test fun reviewIsScopedToOneFieldAndTheActiveOwnerDevice() {
        val edit = info.review(GroupField.ANNOUNCEMENT, "tomorrow")
        val clear = info.review(GroupField.ANNOUNCEMENT, null)
        assertTrue(edit.current(info))
        assertTrue(clear.current(info))
        assertTrue(edit.current(info.copy(cover = version, coverPending = true)))
        assertFalse(edit.current(info.copy(announcementPending = true)))
        assertFalse(clear.current(info.copy(announcement = version.copy(revision = "later"))))
        assertFalse(clear.current(info.copy(group = "other")))
        assertFalse(edit.current(info.copy(deviceId = "other")))
        assertFalse(edit.current(info.copy(accountId = "other")))
        assertFalse(clear.current(info.copy(queryPending = true)))
        assertFalse(clear.current(info.copy(canEdit = false)))
        assertFalse(clear.current(null))
    }

    @Test fun aClearedPhotoStillHasARevisionAndPendingFieldsRejectThePicker() {
        val old = info.review(GroupField.COVER, null)
        val after = info.copy(cover = version.copy(content = null))
        assertFalse(old.current(after))
        assertFalse(old.current(info.copy(coverPending = true)))
        assertTrue(old.current(info.copy(announcementPending = true)))
        assertEquals("revision", after.review(GroupField.COVER, null).expectedRevision)
    }

    @Test fun announcementsArePlainTextAndUseTheWireByteLimit() {
        assertTrue(validAnnouncement("界".repeat(1365) + "a"))
        assertTrue(validAnnouncement("  Morning\n大家好"))
        assertFalse(validAnnouncement("界".repeat(1366)))
        assertFalse(validAnnouncement(" \n\t "))
        assertFalse(validAnnouncement("unsafe\u0000"))
    }
}
