package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.*

class GroupViewTest {
    private fun info(role: GroupRole) = GroupInfo("group", "Trip", role, GroupRoute.LOCAL, 0u, false, 0u, null, null)

    @Test fun temporaryGroupsUseOneDeadlineAndNeverStageAnAccountDraft() {
        val regular = info(GroupRole.OWNER)
        val early = regular.copy(temporary = TemporaryWindow(false, null, 10000uL, 10000uL, 600uL))
        val later = regular.copy(temporary = TemporaryWindow(false, 3000uL, null, 20000uL, 2600uL))
        assertNull(GroupView(info = regular).deadline)
        assertEquals(700L, GroupView(page = GroupPage(listOf(regular, later, early), null), sampledAt = 100L).deadline)
        val view = GroupView(id = "group", info = later, editor = Composer("Trip"), changed = true, sampledAt = 100L)
        assertEquals(2700L, view.deadline)
        assertNull(view.unsaved)
        assertNotNull(view.copy(info = regular).unsaved)
    }

    @Test fun groupRoleIsIndependentOfTheAvailableDevice() {
        assertTrue(GroupRole.OWNER.active)
        assertTrue(GroupRole.MEMBER.active)
        for (role in listOf(GroupRole.DISSOLVED, GroupRole.LEFT)) {
            assertFalse(role.active)
            assertTrue(role.readable)
        }
        for (role in listOf(GroupRole.INVITED, GroupRole.UNKNOWN)) {
            assertFalse(role.active)
            assertFalse(role.readable)
        }
        val waiting = info(GroupRole.MEMBER).copy(route = GroupRoute.WAITING)
        assertTrue(waiting.role.active)
    }

    @Test fun refreshPreservesTheEditorUntilMembershipEnds() {
        val draft = Composer("Next", "original")
        val joined = GroupView(id = "group").updated(info(GroupRole.MEMBER), Timeline(), draft, emptyList(), null)
        assertEquals(draft, joined.editor)
        val editing = joined.copy(changed = true)
        assertEquals(GroupEdit("group", draft), editing.unsaved)
        assertNull(editing.copy(saving = true).unsaved)
        val newer = editing.updated(info(GroupRole.OWNER), Timeline(), Composer("Different"), emptyList(), null)
        assertEquals(draft, newer.editor)
        val reconciling = newer.updated(info(GroupRole.UNKNOWN), Timeline(), null, emptyList(), null)
        assertFalse(reconciling.info!!.role.readable)
        assertEquals(draft, reconciling.editor)
        val resumed = reconciling.updated(info(GroupRole.MEMBER), Timeline(), null, emptyList(), null)
        assertEquals(GroupEdit("group", draft), resumed.unsaved)
        val removed = newer.updated(info(GroupRole.LEFT), Timeline(), draft, emptyList(), null)
        assertNull(removed.editor)
        assertNull(removed.unsaved)
        assertFalse(removed.changed)
    }

    @Test fun waitingForAnotherDeviceIsNotACompletedSend() {
        assertFalse(OperationState.ACCEPTED.terminal)
        assertFalse(OperationState.WAITING.terminal)
        assertFalse(OperationState.RECONCILING.terminal)
        assertFalse(OperationState.ATTENTION.terminal)
        assertTrue(OperationState.COMMITTED.terminal)
        assertTrue(OperationState.CANCELLED.terminal)
        assertTrue(OperationState.REJECTED.terminal)
    }
}
