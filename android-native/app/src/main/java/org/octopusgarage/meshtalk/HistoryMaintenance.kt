package org.octopusgarage.meshtalk

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.MobileSession

// The session owns the deadline. One foreground job sleeps until it is
// due. A pause cancels the wait without advancing or resetting that time.
internal class HistoryMaintenance(
    private val scope: CoroutineScope,
    private val access: MessageAccess,
    private val active: () -> MobileSession?,
    private val changed: (MobileSession) -> Unit,
) {
    private var wake: Job? = null

    fun reschedule() {
        wake?.cancel()
        wake = null
        val owner = active() ?: return
        wake = scope.launch {
            while (active() === owner) {
                val wait = access(false) { it.maintainHistory() } ?: break
                if (active() !== owner) break
                changed(owner)
                delay(wait.toLong())
            }
        }
    }

    suspend fun load() = if (active() != null) access(false) { it.historyStorage() } else null

    suspend fun save(previous: UInt, seconds: UInt): Boolean? {
        val owner = active() ?: return null
        return try {
            access(true) { it.setHistoryRetention(previous, seconds) }
        } finally {
            if (active() === owner) reschedule()
        }
    }
}
