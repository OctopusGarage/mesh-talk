package org.octopusgarage.meshtalk

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import uniffi.mesh_talk_mobile.DeviceOverview
import uniffi.mesh_talk_mobile.LinkSource
import uniffi.mesh_talk_mobile.MobileEnrollment
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.SyncOption

internal data class JoinView(
    val sources: List<LinkSource> = emptyList(),
    val scanning: Boolean = false,
    val joining: Boolean = false,
    val message: Int? = null,
)

internal data class DevicesView(
    val overview: DeviceOverview? = null,
    val saving: Boolean = false,
    val preparing: Boolean = false,
    val code: String? = null,
    val message: Int? = null,
) {
    val editable get() = overview != null && !saving && !preparing && code == null && !overview.invitationActive
}

// Main-thread presentation. Never put invitation or credential material into
// saved state. The only off-queue native call is the atomic cancellation signal.
internal class LinkingController(
    private val app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val refresh: (MobileSession) -> Unit,
    private val published: (String?) -> Unit,
) {
    var joinView by mutableStateOf<JoinView?>(null)
        private set
    var devicesView by mutableStateOf<DevicesView?>(null)
        private set
    private var attempt: MobileEnrollment? = null
    private var wifi: WifiDiscovery? = null
    private var generation = 0L
    private var expiry: Job? = null
    private val deviceUpdates = Channel<MobileSession>(Channel.CONFLATED)

    init {
        // Sync status can change without any message or credential change.
        // Only the visible device screen needs a snapshot for those wakes.
        scope.launch {
            for (owner in deviceUpdates) {
                val current = devicesView ?: continue
                if (owner !== session() || current.saving || current.preparing) continue
                try {
                    val overview = withContext(io) { owner.deviceOverview() }
                    if (owner === session() && current === devicesView) updateDevices(overview)
                } catch (error: Exception) {
                    if (error is CancellationException) throw error
                    if (owner === session() && current === devicesView) {
                        devicesView = current.copy(message = R.string.error_device_read)
                    }
                }
            }
        }
    }

    fun devicesChanged(owner: MobileSession) {
        deviceUpdates.trySend(owner)
    }

    fun scan(additional: Boolean) {
        if (session() != null || joinView?.joining == true) return
        reset()
        val ticket = generation
        joinView = JoinView(message = R.string.join_same_wifi)
        try {
            wifi = WifiDiscovery(app) { ready ->
                if (ticket != generation) return@WifiDiscovery
                if (!ready) {
                    cancelJoin()
                } else if (attempt == null && joinView?.scanning == false) {
                    discover(ticket, additional)
                }
            }.also { it.start() }
        } catch (_: RuntimeException) {
            joinView = JoinView(message = R.string.error_wifi)
        }
    }

    private fun discover(ticket: Long, additional: Boolean) {
        joinView = JoinView(scanning = true)
        scope.launch {
            var pending: MobileEnrollment? = null
            try {
                wifi?.acquire()
                val current = withContext(io + NonCancellable) {
                    val root = app.noBackupFilesDir.absolutePath
                    (if (additional) MobileEnrollment.beginAdditional(root) else MobileEnrollment.begin(root))
                        .also { pending = it }
                }
                if (ticket != generation) return@launch
                attempt = current
                pending = null
                val sources = withContext(io) { current.scan() }
                if (ticket == generation) joinView = JoinView(sources = sources,
                    message = if (sources.isEmpty()) R.string.error_no_device else null)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (ticket == generation) joinView = JoinView(message = R.string.error_scan)
            } finally {
                if (ticket == generation) releaseScan()
                pending?.let { withContext(io + NonCancellable) { it.close() } }
            }
        }
    }

    fun join(source: LinkSource, code: String, history: Boolean) {
        val current = attempt ?: return
        val view = joinView ?: return
        if (view.joining || source !in view.sources) return
        val ticket = generation
        joinView = view.copy(joining = true, message = null)
        scope.launch {
            try {
                val alias = withContext(io) { current.join(source.accountId, source.deviceId, code, history) }
                if (ticket == generation) {
                    reset()
                    published(alias)
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (ticket != generation) return@launch
                if (error is MobileException.Profile) {
                    reset()
                    published(null)
                } else if (error is MobileException.AccountExists) {
                    joinView = view.copy(joining = false,
                        message = R.string.error_join_exists)
                } else {
                    joinView = view.copy(joining = false,
                        message = R.string.error_join)
                }
            }
        }
    }

    fun cancelJoin() {
        reset()
        // An atomic publication may already have won the race with Back.
        published(null)
    }

    private fun releaseScan() {
        wifi?.close()
        wifi = null
    }

    fun reset() {
        ++generation
        expiry?.cancel()
        expiry = null
        joinView = null
        devicesView = null
        releaseScan()
        attempt?.let { old ->
            old.cancel()
            scope.launch(io + NonCancellable) { old.close() }
        }
        attempt = null
    }

    fun showDevices() {
        val owner = session() ?: return
        devicesView = DevicesView()
        devicesChanged(owner)
    }

    private fun changeSetting(change: (MobileSession) -> Unit) {
        val owner = session() ?: return
        val view = devicesView?.takeIf { it.editable } ?: return
        val saving = view.copy(saving = true, message = null)
        devicesView = saving
        scope.launch {
            try {
                val updated = withContext(io) {
                    change(owner)
                    owner.deviceOverview()
                }
                if (owner === session() && devicesView === saving) {
                    devicesView = saving.copy(saving = false, overview = updated)
                    refresh(owner)
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (owner === session() && devicesView === saving) {
                    devicesView = saving.copy(saving = false, message = R.string.error_device_write)
                }
            } finally {
                if (owner === session()) devicesChanged(owner)
            }
        }
    }

    fun setSync(category: SyncOption, enabled: Boolean) =
        changeSetting { it.setSyncCategory(category, enabled) }

    fun renameDevice(label: String, share: Boolean) =
        changeSetting { it.renameDevice(label, share) }

    private fun updateDevices(overview: DeviceOverview) {
        val active = overview.invitationActive
        val view = devicesView ?: return
        val consumed = view.code != null && !active
        devicesView = view.copy(overview = overview, code = view.code.takeIf { active },
            message = if (consumed) R.string.code_expired else view.message)
        if (consumed) expiry?.cancel()
    }

    fun invite(alias: String, password: String, syncAll: Boolean) {
        val owner = session() ?: return
        val view = devicesView ?: return
        if (!view.editable) return
        val ticket = ++generation
        devicesView = view.copy(preparing = true, message = null)
        scope.launch {
            try {
                val code = withContext(io) { owner.startLinkingWithSync(alias, password, syncAll) }
                if (ticket != generation || owner !== session()) return@launch
                devicesView = devicesView?.copy(preparing = false, code = code)
                refresh(owner)
                expiry = scope.launch {
                    delay(120_000)
                    if (ticket == generation) stopInvite()
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (ticket == generation) {
                    devicesView = devicesView?.copy(preparing = false,
                        message = if (error is MobileException.AccountExists)
                            R.string.error_local_alias
                        else R.string.error_invite)
                    refresh(owner)
                }
            }
        }
    }

    fun stopInvite(close: Boolean = false) {
        val view = devicesView ?: return
        if (!close && view.saving) return
        ++generation
        expiry?.cancel()
        devicesView = if (close) null else view.copy(code = null, preparing = false, message = null)
        val owner = session() ?: return
        if (view.code == null && !view.preparing) return
        scope.launch {
            try {
                withContext(io) { owner.stopLinking() }
                if (owner === session()) devicesChanged(owner)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (owner === session()) refresh(owner)
            }
        }
    }
}
