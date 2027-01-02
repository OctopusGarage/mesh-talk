package org.octopusgarage.meshtalk

import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.MobileConference

// Membership resolution runs off main, before starting the PCM clock.
// Only the latest desired roster can activate or reactivate the device.
internal class DistributedMeeting(
    private val scope: CoroutineScope, private val io: CoroutineDispatcher,
    private val media: CallMedia, private val room: MobileConference,
    private val changed: () -> Unit, private val failed: () -> Unit,
) : MeetingSound {
    override var connected = emptySet<String>()
        private set
    private var desired = emptySet<String>()
    private var revision = 0uL
    private var updating: Job? = null
    private var closed = false

    init {
        media.startConference(room) { version, voices ->
            if (!closed && version == revision) {
                connected = voices intersect desired
                changed()
            }
        }
    }

    override fun sync(roster: MeetingRoster) {
        if (closed || desired == roster.seats.keys) return
        // Revoke immediately. Only membership resolution may wait behind IO.
        revision = try {
            room.reviseRoster()
        } catch (_: Exception) {
            return failed()
        }
        desired = roster.seats.keys.toSet()
        connected = emptySet()
        if (updating?.isActive == true) return
        updating = scope.launch {
            try {
                do {
                    val version = revision
                    val selected = desired
                    val active = withContext(io) { room.activateRoster(version, selected.toList()) }
                    if (closed) return@launch
                    if (version == revision) {
                        check(active)
                        media.conferenceActive(version, selected.size > 1)
                    }
                } while (version != revision)
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                if (!closed) failed()
            }
        }
    }

    override fun close() {
        if (closed) return
        closed = true
        updating?.cancel()
        media.close()
        room.stop()
        room.close()
    }
}
