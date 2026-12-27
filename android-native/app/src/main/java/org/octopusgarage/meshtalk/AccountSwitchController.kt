package org.octopusgarage.meshtalk

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.LinkSource
import uniffi.mesh_talk_mobile.MobileAccountSwitch
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession

internal class AccountSwitchController(
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val currentAccount: () -> String?,
    private val finish: (String?, Int?) -> Unit,
) {
    var view by mutableStateOf<SwitchView?>(null)
        private set
    val busy get() = view?.submitting == true
    private var attempt: MobileAccountSwitch? = null

    fun scan(rescan: Boolean = false) {
        val owner = session() ?: return
        val current = currentAccount() ?: return
        if (busy || view?.scanning == true) return
        val pending = SwitchView(current, scanning = true)
        view = pending
        scope.launch {
            try {
                val sources = withContext(io) {
                    if (rescan) owner.rescan()
                    owner.switchSources()
                }
                if (session() === owner && view === pending) {
                    view = SwitchView(current, sources = sources,
                        message = if (sources.isEmpty()) R.string.error_no_device else null)
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() === owner && view === pending) view = SwitchView(current, message = R.string.error_scan)
            }
        }
    }

    fun submit(source: LinkSource, confirmed: Boolean, password: String, code: String) {
        val owner = session() ?: return
        val current = currentAccount() ?: return
        val page = view ?: return
        if (!page.canSubmit(current, source, confirmed, password, code)) return
        val pending = page.copy(submitting = true, message = null)
        view = pending
        scope.launch(NonCancellable) {
            var handle: MobileAccountSwitch? = null
            try {
                val pinned = withContext(io) { owner.prepareAccountSwitch(source.accountId, source.deviceId) }
                handle = pinned
                if (session() !== owner || view !== pending) return@launch
                attempt = pinned
                val alias = withContext(io) { owner.switchAccount(pinned, current, password, code) }
                if (session() === owner && view === pending) finish(alias, null)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() !== owner || view !== pending) return@launch
                val reason = when (error) {
                    is MobileException.AccountExists -> R.string.error_join_exists
                    is MobileException.Conflict -> R.string.switch_policy_conflict
                    is MobileException.Profile -> R.string.switch_recovery
                    else -> R.string.error_join
                }
                if (handle == null) view = page.copy(message = reason) else finish(null, reason)
            } finally {
                if (attempt === handle) attempt = null
                handle?.let { withContext(io) { it.close() } }
            }
        }
    }

    fun back() {
        if (busy) finish(null, null) else reset()
    }

    // Also called on lock or a network transition. Once a commit has won
    // the race, signedOut reads the published profiles on the same I/O queue.
    fun reset() {
        view = null
        attempt?.cancel()
        attempt = null
    }
}
