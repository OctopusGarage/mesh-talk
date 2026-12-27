package org.octopusgarage.meshtalk

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.DeviceOverview
import uniffi.mesh_talk_mobile.LinkSource
import uniffi.mesh_talk_mobile.MobileEnrollment
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession

internal data class JoinView(
    val sources: List<LinkSource> = emptyList(),
    val scanning: Boolean = false,
    val joining: Boolean = false,
    val message: String? = null,
)

internal data class DevicesView(
    val overview: DeviceOverview? = null,
    val preparing: Boolean = false,
    val code: String? = null,
    val message: String? = null,
)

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

    fun scan(additional: Boolean) {
        if (session() != null || joinView?.joining == true) return
        reset()
        val ticket = generation
        joinView = JoinView(message = "Connect to the same Wi-Fi as your other device.")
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
            joinView = JoinView(message = "Couldn’t access Wi-Fi. Check local network permissions.")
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
                    message = if (sources.isEmpty()) "No devices found. Enable discovery on your other device and try again." else null)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (ticket == generation) joinView = JoinView(message = "Couldn’t scan this network. Try again.")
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
                        message = "This account or login name is already on the phone. Cancel to sign in.")
                } else {
                    joinView = view.copy(joining = false,
                        message = "Couldn’t link. Check the device and ask for a new code.")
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
        refresh(owner)
    }

    fun setHistorySync(enabled: Boolean) {
        val owner = session() ?: return
        val ticket = generation
        scope.launch {
            try {
                withContext(io) { owner.setHistorySync(enabled) }
                if (owner === session()) refresh(owner)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (ticket == generation) devicesView = devicesView?.copy(message = "Couldn’t change history sync.")
            }
        }
    }

    fun updateDevices(overview: DeviceOverview) {
        val active = overview.invitationActive
        val view = devicesView ?: return
        val consumed = view.code != null && !active
        devicesView = view.copy(overview = overview, code = view.code.takeIf { active },
            message = if (consumed) "This code is no longer active." else view.message)
        if (consumed) expiry?.cancel()
    }

    fun invite(alias: String, password: String) {
        val owner = session() ?: return
        val view = devicesView ?: return
        if (view.preparing || view.code != null) return
        val ticket = ++generation
        devicesView = view.copy(preparing = true, message = null)
        scope.launch {
            try {
                val code = withContext(io) { owner.startLinking(alias, password) }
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
                            "That login name is already used on this phone. Choose another name."
                        else "Check your login name, password and Nearby connection.")
                    refresh(owner)
                }
            }
        }
    }

    fun stopInvite(close: Boolean = false) {
        val view = devicesView ?: return
        ++generation
        expiry?.cancel()
        devicesView = if (close) null else view.copy(code = null, preparing = false, message = null)
        val owner = session() ?: return
        if (view.code == null && !view.preparing) return
        scope.launch {
            try {
                withContext(io) { owner.stopLinking() }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (owner === session()) refresh(owner)
            }
        }
    }
}
