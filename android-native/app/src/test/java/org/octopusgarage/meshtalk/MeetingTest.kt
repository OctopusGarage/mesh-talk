package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.VoiceSignal

class MeetingTest {
    private val mail = mutableListOf<Pair<String, VoiceSignal>>()
    private val people = mapOf("h" to "H", "a" to "A", "b" to "B", "c" to "C", "d" to "D", "a2" to "A")
    private fun room(self: String = "h") = MeetingRoster(self, people.getValue(self), "h", "H") { id, signal ->
        mail.add(id to signal)
    }

    @Test fun oneSlotPerAccountAndHostWaitsForEachOldDeviceBeforeAdmittingTheNext() {
        val host = room()
        host.join("a", "A")
        val first = VoiceSignal.Roster(1u, listOf("h", "a"))
        assertEquals(listOf("a" to first), mail)
        host.sent("a", first, true)
        mail.clear()
        host.join("a2", "A")
        host.join("b", "B")
        host.join("c", "C")
        host.join("d", "D")
        val second = VoiceSignal.Roster(2u, listOf("h", "a", "b"))
        assertEquals(listOf("a" to second), mail)
        host.ready("b", 2u)
        host.ready("a", 1u)
        assertFalse("b" in host.seats)
        host.ready("a", 2u)
        assertEquals("b" to second, mail.last())
        host.sent("b", second, true)
        val last = VoiceSignal.Roster(3u, listOf("h", "a", "b", "c"))
        assertEquals(listOf("a" to last, "b" to last), mail.takeLast(2))
        host.ready("a", 3u)
        assertFalse("c" in host.seats)
        host.ready("b", 3u)
        host.sent("c", last, true)
        assertEquals("c" to last, mail.last())
        assertEquals(setOf("h", "a", "b", "c"), host.seats.keys)
        assertNull(host.pending)
    }

    @Test fun cancellationTimeoutRemovalAndSendFailureRollbackWithANewerRevision() {
        val host = room()
        host.join("a", "A")
        host.sent("a", mail.single().second as VoiceSignal.Roster, true)
        host.join("b", "B")
        host.leave("b")
        host.ready("a", 2u)
        assertEquals("a" to VoiceSignal.Roster(3u, listOf("h", "a")), mail.last())
        host.join("b", "B")
        val stale = checkNotNull(host.pending)
        host.timeout(stale)
        host.join("c", "C")
        host.timeout(stale)
        host.ready("a", 6u)
        val failed = mail.last().second as VoiceSignal.Roster
        host.sent("c", failed, false)
        assertEquals("a" to VoiceSignal.Roster(7u, listOf("h", "a")), mail.last())
        host.join("b", "B")
        host.recheck(people - "a")
        host.ready("a", 8u)
        assertEquals(setOf("h"), host.seats.keys)
        assertNull(host.pending)
        host.recheck(people - "h")
        assertTrue(host.ended)
    }

    @Test fun joinerChecksCompleteRosterAndOffersOnlyToExistingMembers() {
        val guest = room("b")
        val slots = listOf("h", "a", "b")
        val approved = VoiceSignal.Roster(2u, slots)
        guest.roster("a", approved, people)
        guest.roster("h", approved, people - "a")
        guest.roster("h", approved.copy(devices = slots + "a2"), people)
        guest.roster("h", approved.copy(devices = listOf("h", "a")), people)
        assertTrue(guest.joining)
        guest.roster("h", approved, people)
        assertFalse(guest.joining)
        val original = guest.seats.getValue("a")
        assertTrue(original.offer)
        assertTrue(mail.isEmpty())
        guest.roster("h", VoiceSignal.Roster(3u, slots + "c"), people)
        assertFalse(guest.seats.getValue("c").offer)
        assertSame(original, guest.seats.getValue("a"))
        guest.roster("h", approved, people)
        assertEquals(listOf("h" to VoiceSignal.Ready(3u)), mail)
        guest.leave("h")
        guest.roster("h", approved.copy(revision = 4u), people)
        assertFalse("h" in guest.seats)
        assertFalse(guest.ended)
        guest.leave("c")
        guest.leave("a")
        assertTrue(guest.ended)
    }

    @Test fun wrongRevisionAndStaleRecoveryCannotChangeTheCurrentAudio() {
        val pair = VoiceExchange(VoiceSeat("B", 7u, false))
        val offer = VoiceSignal.Offer("first", 7u, "sdp", true, null)
        assertFalse(pair.offer(offer.copy(revision = 1u)))
        assertFalse(pair.offer(offer.copy(replaces = "first")))
        assertTrue(pair.offer(offer))
        assertFalse(pair.offer(offer))
        assertEquals(VoiceSignal.Answer("first", 7u, "reply", true), pair.local("reply"))
        assertFalse(pair.beginRepair("stale", 7u))
        assertTrue(pair.beginRepair("first", 7u))
        assertFalse(pair.beginRepair("first", 7u))
        val fresh = offer.copy(connection = "next", replaces = "first")
        assertTrue(pair.offer(fresh))
        assertFalse(pair.offer(fresh.copy(connection = "third", replaces = "next")))
        pair.stable()
        assertTrue(pair.offer(fresh.copy(connection = "third", replaces = "next")))
    }

    @Test fun onlyTheOriginalOffererCanReplaceAnAcknowledgedConnection() {
        val pair = VoiceExchange(VoiceSeat("A", 3u, true))
        assertTrue(pair.start("id"))
        val first = VoiceSignal.Offer("id", 3u, "sdp", true, null)
        assertEquals(first, pair.local("sdp"))
        assertFalse(pair.beginRepair("id", 3u))
        val answer = VoiceSignal.Answer("id", 3u, "reply", true)
        assertFalse(pair.answer(answer.copy(connection = "old")))
        assertTrue(pair.answer(answer))
        assertFalse(pair.answer(answer))
        assertFalse(pair.beginRepair("id", 2u))
        assertTrue(pair.beginRepair("id", 3u))
        assertTrue(pair.start("replacement"))
        assertEquals(first.copy(connection = "replacement", replaces = "id"), pair.local("sdp"))
        assertFalse(pair.answer(answer))
        assertTrue(pair.answer(answer.copy(connection = "replacement", recovery = false)))
        pair.stable()
        assertFalse(pair.beginRepair("replacement", 3u))
    }

    @Test fun localCallsStayCompatibleAndExtendedInvitesNeverDowngradeSilently() {
        assertEquals(MeetingMode.Four, MeetingMode.Automatic.choose(9, sharedRoutes = false))
        assertEquals(MeetingMode.Four, MeetingMode.Four.choose(8, sharedRoutes = false))
        assertNull(MeetingMode.Eight.choose(1, sharedRoutes = false))
    }

    @Test fun formatFollowsReachableDeviceCountUnlessTheHostChoosesOneCallOnly() {
        assertEquals(MeetingMode.Four, MeetingMode.Automatic.choose(3, sharedRoutes = true))
        assertEquals(MeetingMode.Eight, MeetingMode.Automatic.choose(4, sharedRoutes = true))
        assertEquals(MeetingMode.Four, MeetingMode.Four.choose(8, sharedRoutes = true))
        assertEquals(MeetingMode.Eight, MeetingMode.Eight.choose(2, sharedRoutes = true))
        val host = MeetingRoster("h", "H", "h", "H", 8) { device, packet -> mail.add(device to packet) }
        repeat(7) { index ->
            val id = "guest$index"
            val existing = host.seats.keys - "h"
            host.join(id, "account$index")
            val proposed = checkNotNull(host.pending).roster
            existing.forEach { host.ready(it, proposed.revision) }
            assertEquals(id to proposed, mail.last())
            host.sent(id, proposed, true)
        }
        host.join("extra", "ninth")
        assertEquals(8, host.seats.size)
        assertNull(host.pending)
    }

    @Test fun removedParticipantCannotReturnOnAnotherDeviceDuringThisMeeting() {
        val host = room()
        host.join("a", "A")
        host.sent("a", mail.single().second as VoiceSignal.Roster, true)
        host.remove("a")
        assertTrue(mail.contains("a" to VoiceSignal.End))
        host.join("a2", "A")
        assertEquals(setOf("h"), host.seats.keys)
        assertNull(host.pending)
    }
}
