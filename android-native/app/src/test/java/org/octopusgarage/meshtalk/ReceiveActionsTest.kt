package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.AttachmentStatus
import uniffi.mesh_talk_mobile.FileConsent

class ReceiveActionsTest {
    @Test fun onlyAnApprovedIncompleteFileCanPauseAndOnlyAPausedFileCanResume() {
        fun actions(consent: FileConsent, ready: Boolean = false, oversized: Boolean = false) =
            AttachmentStatus(ready, 1u, 3u, consent).receiveActions(oversized)
        assertEquals(listOf(ReceiveAction.Receive, ReceiveAction.Decline), actions(FileConsent.ASK))
        assertEquals(listOf(ReceiveAction.Receive), actions(FileConsent.DECLINED))
        assertEquals(listOf(ReceiveAction.Pause, ReceiveAction.Decline), actions(FileConsent.ACCEPTED))
        assertEquals(listOf(ReceiveAction.Resume, ReceiveAction.Decline), actions(FileConsent.PAUSED))
        assertEquals(listOf(ReceiveAction.Decline), actions(FileConsent.PAUSED, oversized = true))
        assertTrue(actions(FileConsent.AUTOMATIC).isEmpty())
        for (consent in FileConsent.entries) assertTrue(actions(consent, ready = true).isEmpty())
    }
}
