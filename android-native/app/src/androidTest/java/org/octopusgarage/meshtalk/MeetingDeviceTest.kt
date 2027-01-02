package org.octopusgarage.meshtalk

import android.Manifest
import android.app.Application
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioManager
import androidx.activity.compose.setContent
import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.webrtc.SessionDescription
import uniffi.mesh_talk_mobile.*

class MeetingDeviceTest {
    private val changes = object : MobileChanges {
        override fun changed() {}
        override fun devicesChanged() {}
        override fun filesChanged() {}
    }

    private suspend fun until(stage: String, done: suspend () -> Boolean) {
        val start = android.os.SystemClock.elapsedRealtime()
        while (!done()) {
            check(android.os.SystemClock.elapsedRealtime() - start < 45_000) { stage }
            delay(120)
        }
    }

    // Requires an isolated Wi-Fi network with multicast loopback, two
    // temporary profiles and explicit operator permission to open audio.
    @Test fun joinAndHostOverSignedGroupSignals() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("meetingFixture") == "isolated")
        val runner = InstrumentationRegistry.getInstrumentation()
        val app = runner.targetContext.applicationContext as Application
        assertEquals(PackageManager.PERMISSION_GRANTED, app.checkSelfPermission(Manifest.permission.RECORD_AUDIO))
        val activity = runner.startActivitySync(
            Intent(app, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val base = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "meeting-").toFile()
        val wifi = WifiDiscovery(app) {}
        fun profile(name: String) = MobileSession.register(base.resolve(name).apply { mkdir() }.absolutePath, name,
            UUID.randomUUID().toString(), name)
        try {
            runner.runOnMainSync { wifi.start(); wifi.acquire() }
            profile("Caller").use { first ->
                profile("Second").use { other ->
                    runBlocking { exercise(app, activity, first, other) }
                }
            }
        } finally {
            runner.runOnMainSync { wifi.close(); activity.finish() }
            check(base.deleteRecursively())
        }
    }

    private suspend fun exercise(app: Application, activity: MainActivity, first: MobileSession, other: MobileSession) {
        val me = first.connect(changes)
        val peer = other.connect(changes)
        first.setInvisible(false)
        other.setInvisible(false)
        first.rescan()
        other.rescan()
        until("UDP discovery") {
            first.inboxPage(true, null, null).people.any { it.accountId == peer.accountId } &&
                other.inboxPage(true, null, null).people.any { it.accountId == me.accountId }
        }
        val group = first.beginGroup("Meeting", listOf(peer.accountId)).use { it.finish() }
        until("Invitation") { runCatching { other.groupInfo(group).role == GroupRole.INVITED }.getOrDefault(false) }
        other.groupAction(group, other.groupOperationId(), GroupAction.ACCEPT, null)
        until("Membership") {
            runCatching {
                peer.deviceId in first.voiceTargets(group) && me.deviceId in other.voiceTargets(group)
            }.getOrDefault(false)
        }
        val main = Dispatchers.Main.immediate
        val scope = CoroutineScope(SupervisorJob() + main)
        val io = Dispatchers.IO.limitedParallelism(1)
        val calls = DirectCalls(app, scope, io, { first }, { _, _ -> }, {}) { true }
        val meetings = calls.meetings
        val audio = checkNotNull(app.getSystemService(AudioManager::class.java))
        val mode = audio.mode
        suspend fun pump() {
            val inbox = withContext(io) { first.inbox() }
            assertTrue(inbox.callSignals.isEmpty())
            withContext(main) { meetings.receive(first, inbox.voiceSignals) }
        }
        suspend fun await(phase: CallPhase) {
            until("Meeting phase $phase") {
                pump()
                val actual = meetings.view?.phase
                check(actual != CallPhase.Ended || phase == CallPhase.Ended) { "Unexpected meeting termination" }
                actual == phase
            }
        }
        val incoming = mutableListOf<IncomingVoiceSignal>()
        suspend fun take(signal: Class<out VoiceSignal>): IncomingVoiceSignal {
            until("Missing ${signal.simpleName}") {
                pump()
                incoming.addAll(other.inbox().voiceSignals)
                incoming.any { signal.isInstance(it.signal) }
            }
            return incoming.removeAt(incoming.indexOfFirst { signal.isInstance(it.signal) })
        }
        fun send(id: String, signal: VoiceSignal) =
            other.beginVoiceSignal(group, id, me.deviceId, signal).use { it.finish() }
        try {
            withContext(main) { meetings.enter(group, "Meeting", null) }
            await(CallPhase.Permission)
            withContext(main) {
                meetings.permission(checkNotNull(meetings.view), false)
                assertEquals(CallPhase.Ended, meetings.view?.phase)
                meetings.leave()
            }
            assertTrue(other.inbox().voiceSignals.isEmpty())
            assertEquals(mode, audio.mode)
            withContext(main) {
                val prompt = PermissionTransition()
                activity.setContent {
                    androidx.compose.runtime.CompositionLocalProvider(LocalPermissionTransition provides prompt) {
                        meetings.view?.let { MeetingScreen(it, meetings) }
                    }
                }
                meetings.enter(group, "Meeting", null)
            }
            val id = take(VoiceSignal.Announce::class.java).meeting
            send(id, VoiceSignal.Join)
            val list = take(VoiceSignal.Roster::class.java).signal as VoiceSignal.Roster
            assertEquals(setOf(me.deviceId, peer.deviceId), list.devices.toSet())
            CallMediaDeviceTest.Receiver(emptyList(), false).use { remote ->
                send(id, VoiceSignal.Offer("incoming", list.revision, remote.description(true), true, null))
                val answer = take(VoiceSignal.Answer::class.java).signal as VoiceSignal.Answer
                remote.remote(SessionDescription.Type.ANSWER, answer.sdp)
                await(CallPhase.Live)
                assertTrue(remote.hasAudio)
                remote.awaitAudio()
                withContext(main) {
                    calls.dial(peer.accountId, "Second", false)
                    assertNull(calls.view)
                    meetings.toggleMute()
                    assertTrue(checkNotNull(meetings.view).muted)
                    meetings.remove(checkNotNull(meetings.view).people.single())
                }
                take(VoiceSignal.End::class.java)
                await(CallPhase.Calling)
                withContext(main) { meetings.leave() }
            }
            until("Host audio release") { audio.mode == mode }
            val next = UUID.randomUUID().toString()
            send(next, VoiceSignal.Announce)
            until("Join banner") { pump(); meetings.invites[group]?.id == next }
            withContext(main) { meetings.enter(group, "Meeting", checkNotNull(meetings.invites[group])) }
            assertEquals(next, take(VoiceSignal.Join::class.java).meeting)
            send(next, VoiceSignal.Roster(1u, listOf(peer.deviceId, me.deviceId)))
            val offer = take(VoiceSignal.Offer::class.java).signal as VoiceSignal.Offer
            CallMediaDeviceTest.Receiver(emptyList(), false).use { remote ->
                remote.remote(SessionDescription.Type.OFFER, offer.sdp)
                send(next, VoiceSignal.Answer(offer.connection, offer.revision, remote.description(false), true))
                await(CallPhase.Live)
                assertTrue(remote.hasAudio)
                remote.awaitAudio()
                withContext(main) { calls.reset() }
                assertNull(meetings.view)
                assertTrue(meetings.invites.isEmpty())
                until("Participant audio release") { audio.mode == mode }
            }
            withContext(main) { meetings.enter(group, "Meeting", null, MeetingMode.Eight) }
            await(CallPhase.Ended)
            assertEquals(R.string.meeting_routes_required, meetings.view?.message)
            assertTrue(other.inbox().voiceSignals.isEmpty())
            withContext(main) { meetings.leave() }
            for (phone in listOf(first, other)) {
                phone.setRoutedDiscovery(true)
                phone.setOfficePolicy(noOfficeAccess().copy(enabled = true, send = true,
                    receive = true, introductions = true, callSignals = true))
                phone.rescan()
            }
            until("Routes after enabling group calls") {
                peer.deviceId in first.voiceTargets(group) && me.deviceId in other.voiceTargets(group)
            }
            withContext(main) { meetings.enter(group, "Meeting", null, MeetingMode.Eight) }
            val announced = take(VoiceSignal.Announce::class.java)
            assertTrue(announced.distributed)
            val conference = announced.meeting
            other.beginDistributedSignal(group, conference, me.deviceId, VoiceSignal.Join).use { it.finish() }
            val admitted = take(VoiceSignal.Roster::class.java)
            assertTrue(admitted.distributed)
            val roster = (admitted.signal as VoiceSignal.Roster).devices
            assertEquals(setOf(peer.deviceId, me.deviceId), roster.toSet())
            other.beginConference(group, conference).use { remote ->
                assertTrue(remote.activateRoster(remote.reviseRoster(), roster))
                val samples = ByteArray(320)
                val streaming = scope.launch(Dispatchers.IO) {
                    while (isActive) {
                        remote.capture(samples)
                        remote.playback()
                        delay(20)
                    }
                }
                try {
                    until("Both participants must receive authenticated audio") {
                        pump()
                        other.inbox()
                        val call = checkNotNull(meetings.view)
                        check(call.phase != CallPhase.Ended) { "Distributed call ended" }
                        call.phase == CallPhase.Live && call.people.single().connected &&
                            remote.audible() == listOf(me.deviceId)
                    }
                    withContext(main) {
                        meetings.toggleMute()
                        assertTrue(checkNotNull(meetings.view).muted)
                        meetings.leave(everyone = true)
                    }
                    until("Distributed end") {
                        other.inbox().voiceSignals.any {
                            it.distributed && it.meeting == conference && it.signal == VoiceSignal.End
                        }
                    }
                } finally {
                    streaming.cancelAndJoin()
                    remote.stop()
                }
            }
            until("Distributed audio release") { audio.mode == mode }
        } finally {
            withContext(main) { calls.reset(); scope.cancel(); activity.setContent {} }
            withContext(io) { first.lock(); other.lock() }
        }
    }
}
