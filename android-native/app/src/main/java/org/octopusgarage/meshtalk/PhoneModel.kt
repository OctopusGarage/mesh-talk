package org.octopusgarage.meshtalk

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.mesh_talk_mobile.*

internal enum class NetworkState { Off, Waiting, Starting, Active, Denied, Failed }

internal data class PhoneState(
    val lockGeneration: Long = 0L,
    val hasProfile: Boolean? = null,
    val unlocking: Boolean = false,
    val me: PhoneIdentity? = null,
    val network: NetworkState = NetworkState.Off,
    val people: List<Person> = emptyList(),
    val peer: Person? = null,
    val messages: List<Message> = emptyList(),
    val composer: Composer = Composer(),
    val loading: Boolean = false,
    val sending: Boolean = false,
    val limit: Int = 40,
    val problem: String? = null,
)

// The main thread owns presentation and session selection. All synchronous
// UniFFI calls, including destruction, execute serially on the I/O dispatcher.
internal class PhoneModel(app: Application) : AndroidViewModel(app) {
    private val root by lazy { app.noBackupFilesDir }
    private val io = Dispatchers.IO.limitedParallelism(1)
    private val view = MutableStateFlow(PhoneState())
    val state = view.asStateFlow()
    private var ui: PhoneState
        get() = view.value
        set(next) { view.value = next }

    private val refreshes = Channel<MobileSession>(Channel.CONFLATED)
    private var session: MobileSession? = null
    private var generation = 0L
    private var screen = 0L
    private var networkRevision = 0L
    private var wifi: WifiDiscovery? = null
    private var save: Job? = null

    init {
        viewModelScope.launch {
            val exists = profileExists()
            if (generation == 0L) ui = ui.copy(hasProfile = exists)
            for (owner in refreshes) {
                if (session !== owner) continue
                val selection = screen
                val revision = networkRevision
                val peer = ui.peer
                val limit = ui.limit
                try {
                    val (inbox, rows) = withContext(io) {
                        owner.inbox() to peer?.let { owner.history(it.accountId, limit.toUInt()) }
                    }
                    if (session !== owner || revision != networkRevision) continue
                    ui = ui.copy(people = inbox.people)
                    if (selection == screen && peer != null && rows != null) {
                        ui = ui.copy(
                            messages = rows,
                            peer = inbox.people.find { it.accountId == peer.accountId }
                                ?: peer.copy(nearby = false),
                        )
                    }
                    if (inbox.more) refreshes.trySend(owner)
                } catch (error: Exception) {
                    report(owner, error, "Couldn’t refresh the conversation.")
                }
            }
        }
    }

    private suspend fun profileExists() = withContext(io) { File(root, "profile").exists() }

    // Never retain a presence indicator from a retired network while Rust
    // drains connections or reopens the offline store.
    private fun leaveNetwork(next: NetworkState) {
        ui = ui.copy(
            network = next,
            people = ui.people.filter { it.hasHistory || it.hasDraft }.map { it.copy(nearby = false) },
            peer = ui.peer?.copy(nearby = false),
        )
    }

    private fun report(owner: MobileSession, error: Exception, message: String) {
        if (error is CancellationException) throw error
        if (owner === session) ui = ui.copy(problem = message)
    }

    fun unlock(name: String?, password: String) {
        if (session != null || ui.unlocking || ui.hasProfile == null) return
        val ticket = ++generation
        ui = ui.copy(unlocking = true, problem = null)
        viewModelScope.launch {
            var opened: MobileSession? = null
            try {
                val me = withContext(io + NonCancellable) {
                    MobileSession.open(root.absolutePath, password, name)
                        .also { opened = it }.identity()
                }
                if (ticket != generation) return@launch
                val owner = checkNotNull(opened)
                session = owner
                opened = null
                ui = PhoneState(hasProfile = true, me = me)
                refreshes.trySend(owner)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                val exists = profileExists()
                if (ticket == generation) ui = ui.copy(
                    hasProfile = exists,
                    unlocking = false,
                    problem = if (name == null) "Couldn’t unlock. Check your password and try again."
                        else "Couldn’t create this profile. Check your name and available storage.",
                )
            } catch (_: LinkageError) {
                if (ticket == generation) ui = ui.copy(unlocking = false, problem = "This build can’t load the messaging engine.")
            } finally {
                opened?.let { withContext(io + NonCancellable) { retire(it) } }
            }
        }
    }

    fun permissionDenied() {
        if (session == null) return
        stopDiscovery(NetworkState.Denied)
    }

    fun startDiscovery() {
        val owner = session ?: return
        if (wifi != null) {
            if (ui.network == NetworkState.Active) viewModelScope.launch {
                try { withContext(io) { owner.rescan() } }
                catch (error: Exception) { report(owner, error, "Couldn’t refresh nearby people.") }
            }
            return
        }
        ui = ui.copy(network = NetworkState.Waiting, problem = null)
        try {
            wifi = WifiDiscovery(getApplication<Application>()) { ready ->
                if (session === owner) networkChanged(owner, ready)
            }.also { it.start() }
        } catch (_: RuntimeException) {
            stopDiscovery(NetworkState.Failed)
        }
    }

    private fun networkChanged(owner: MobileSession, ready: Boolean) {
        val revision = ++networkRevision
        if (ready) {
            try { wifi?.acquire() } catch (_: RuntimeException) {
                stopDiscovery(NetworkState.Failed)
                return
            }
        }
        if (ready) ui = ui.copy(network = NetworkState.Starting) else leaveNetwork(NetworkState.Waiting)
        viewModelScope.launch {
            try {
                val identity = withContext(io) {
                    if (!ready) {
                        owner.disconnect()
                        owner.identity()
                    } else {
                        owner.connect(object : MobileChanges {
                            override fun changed() { refreshes.trySend(owner) }
                        }).also {
                            check(it.connected)
                            owner.rescan()
                        }
                    }
                }
                if (session !== owner || revision != networkRevision) return@launch
                ui = ui.copy(me = identity, network = if (ready) NetworkState.Active else NetworkState.Waiting)
                refreshes.trySend(owner)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session === owner && revision == networkRevision) {
                    if (ready) stopDiscovery(NetworkState.Failed) else lock()
                }
            }
        }
    }

    fun stopDiscovery(next: NetworkState = NetworkState.Off) {
        val owner = session ?: return
        val revision = ++networkRevision
        wifi?.close()
        wifi = null
        leaveNetwork(next)
        viewModelScope.launch {
            try {
                withContext(io) { owner.disconnect() }
                if (owner === session && revision == networkRevision) refreshes.trySend(owner)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session === owner && revision == networkRevision) lock()
            }
        }
    }

    fun visibility(invisible: Boolean) {
        val owner = session ?: return
        viewModelScope.launch {
            try {
                val me = withContext(io) { owner.setInvisible(invisible); owner.identity() }
                if (owner === session) ui = ui.copy(me = me)
            } catch (error: Exception) { report(owner, error, "Couldn’t change visibility.") }
        }
    }

    fun open(peer: Person) {
        val owner = session ?: return
        val selection = ++screen
        ui = ui.copy(peer = peer, messages = emptyList(), composer = Composer(), loading = true, limit = 40, problem = null)
        viewModelScope.launch {
            try {
                val (rows, draft) = withContext(io) { owner.history(peer.accountId, 40u) to owner.draft(peer.accountId) }
                if (owner !== session || selection != screen) return@launch
                ui = ui.copy(messages = rows, loading = false, composer = Composer(draft.text, draft.replyTo, draft.pendingRequest))
            } catch (error: Exception) {
                if (selection == screen) {
                    ui = ui.copy(peer = null, loading = false)
                    report(owner, error, "Couldn’t open this conversation.")
                }
            }
        }
    }

    fun older() {
        ui = ui.copy(limit = (ui.limit + 40).coerceAtMost(160))
        session?.let { refreshes.trySend(it) }
    }

    fun edit(next: Composer) {
        val owner = session ?: return
        val peer = ui.peer ?: return
        if (ui.loading || ui.sending || next.text.toByteArray().size > Composer.MAX_BYTES) return
        ui = ui.copy(composer = next)
        save?.cancel()
        save = viewModelScope.launch {
            delay(300)
            persist(owner, peer, next)
        }
    }

    private suspend fun persist(owner: MobileSession, peer: Person, draft: Composer) {
        try {
            withContext(io) { owner.saveDraft(peer.accountId, draft.text, draft.replyTo) }
        } catch (error: Exception) { report(owner, error, "Couldn’t save this draft.") }
    }

    fun back() {
        val owner = session ?: return
        val peer = ui.peer ?: return
        val pending = ui.composer
        val shouldSave = !ui.loading && !ui.sending
        ++screen
        save?.cancel()
        ui = ui.copy(peer = null, messages = emptyList(), composer = Composer(), loading = false, sending = false)
        viewModelScope.launch {
            if (shouldSave) persist(owner, peer, pending)
            refreshes.trySend(owner)
        }
    }

    fun send() {
        val owner = session ?: return
        val peer = ui.peer ?: return
        val selection = screen
        if (ui.sending || !ui.composer.valid || ui.network != NetworkState.Active) return
        save?.cancel()
        val request = ui.composer.submit()
        ui = ui.copy(composer = request, sending = true, problem = null)
        viewModelScope.launch {
            try {
                withContext(io) {
                    owner.send(peer.accountId, request.text, request.replyTo, checkNotNull(request.requestId))
                }
                if (owner === session && selection == screen) {
                    ui = ui.copy(sending = false, composer = ui.composer.accept(request))
                }
                refreshes.trySend(owner)
            } catch (error: Exception) {
                if (owner === session && selection == screen) {
                    ui = ui.copy(sending = false)
                    report(owner, error, "Couldn’t confirm this send. Tap send to retry.")
                }
            }
        }
    }

    fun dismissProblem() { ui = ui.copy(problem = null) }

    fun lock() {
        if (ui.hasProfile == null && session == null) return
        val ticket = ++generation
        ++screen
        ++networkRevision
        val current = ui
        val owner = session
        session = null
        save?.cancel()
        wifi?.close()
        wifi = null
        ui = PhoneState(lockGeneration = ticket)
        viewModelScope.launch(NonCancellable) {
            val success = withContext(io) {
                if (owner == null) return@withContext true
                val saved = try {
                    if (!current.loading && !current.sending) current.peer?.let {
                        owner.saveDraft(it.accountId, current.composer.text, current.composer.replyTo)
                    }
                    true
                } catch (_: Exception) { false }
                retire(owner) && saved
            }
            // Enrollment may have finished after onStop. Recheck the published
            // profile on the same queue before offering to create another one.
            val exists = profileExists()
            if (ticket == generation) ui = ui.copy(
                hasProfile = exists,
                problem = if (success) null else "Couldn’t finish saving. Unlock to check your draft.",
            )
        }
    }

    private fun retire(owner: MobileSession): Boolean {
        return try { owner.lock(); true } catch (_: Exception) { false } finally { owner.close() }
    }

    override fun onCleared() {
        if (session != null) lock()
        refreshes.close()
        super.onCleared()
    }
}
