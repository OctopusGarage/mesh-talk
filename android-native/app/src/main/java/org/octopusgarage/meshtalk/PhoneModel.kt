package org.octopusgarage.meshtalk

import android.app.Application
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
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
    val entry: AccountEntry? = null,
    val entryUnavailable: Boolean = false,
    val unlocking: Boolean = false,
    val suggestedLogin: String? = null,
    val secondFactor: Boolean = false,
    val me: PhoneIdentity? = null,
    val appearance: PhoneAppearance? = null,
    val changingAppearance: Boolean = false,
    val appearanceUnavailable: Boolean = false,
    val network: NetworkState = NetworkState.Off,
    val people: List<Person> = emptyList(),
    val peer: Person? = null,
    val messages: List<Message> = emptyList(),
    val composer: Composer = Composer(),
    val loading: Boolean = false,
    val sending: Boolean = false,
    val limit: Int = 40,
    val problem: Int? = null,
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
    private var appearanceRevision = 0L
    private var wifi: WifiDiscovery? = null
    private var save: Job? = null
    val profile = ProfileController(app, viewModelScope, io, { session }, { ui.me }) { refreshes.trySend(it) }
    val security = SecurityController(app, viewModelScope, io, { session }, { ui.me }) { refreshes.trySend(it) }
    val switching = AccountSwitchController(viewModelScope, io, { session }, { ui.me?.accountId }, ::finishSession)
    val linking = LinkingController(app, viewModelScope, io, { session }, { refreshes.trySend(it) }) { alias ->
        val ticket = ++generation
        ui = PhoneState(lockGeneration = ticket)
        viewModelScope.launch {
            val profile = signedOut(ticket)
            if (ticket == generation) ui = profile.copy(suggestedLogin = alias)
        }
    }

    init {
        viewModelScope.launch {
            val profile = signedOut(0)
            if (generation == 0L) ui = profile
            for (owner in refreshes) {
                if (session !== owner || switching.busy) continue
                val selection = screen
                val revision = networkRevision
                val peer = ui.peer
                val limit = ui.limit
                val preferences = appearanceRevision
                // Retry a damaged file on an explicit edit or the next unlock,
                // never on each incoming message.
                val readingAppearance = !ui.changingAppearance && !ui.appearanceUnavailable
                val watched = security.watchedEditor()
                try {
                    var appearance: PhoneAppearance? = null
                    var expired = false
                    val (inbox, rows, identity) = withContext(io) {
                        val inbox = owner.inbox()
                        expired = watched?.isClosed() == true
                        if (readingAppearance) {
                            try { appearance = owner.appearance() } catch (_: MobileException) {
                                // Failure of a preference file cannot lock the user out of chat.
                            }
                        }
                        Triple(inbox, peer?.let { owner.history(it.accountId, limit.toUInt()) }, owner.identity())
                    }
                    if (session !== owner || revision != networkRevision || switching.busy) continue
                    ui = ui.copy(people = inbox.people, me = identity)
                    if (watched != null && expired) security.invalidate(watched)
                    if (preferences == appearanceRevision && readingAppearance) {
                        ui = ui.copy(
                            appearance = appearance ?: ui.appearance,
                            appearanceUnavailable = appearance == null,
                            problem = ui.problem ?: if (appearance == null) R.string.error_appearance else null,
                        )
                    }
                    if (linking.devicesView != null) linking.devicesChanged(owner)
                    if (switching.view?.sources?.isEmpty() == true && inbox.people.any { it.nearby }) {
                        switching.scan()
                    }
                    if (selection == screen && peer != null && rows != null) {
                        ui = ui.copy(
                            messages = rows,
                            peer = inbox.people.find { it.accountId == peer.accountId }
                                ?: peer.copy(nearby = false),
                        )
                    }
                    if (inbox.more) refreshes.trySend(owner)
                } catch (error: Exception) {
                    report(owner, error, R.string.error_chat_refresh)
                }
            }
        }
    }

    private suspend fun signedOut(ticket: Long) = withContext(io) {
        val options = try {
            localProfiles(root.absolutePath)
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            null
        } catch (_: LinkageError) {
            null
        }
        PhoneState(
            lockGeneration = ticket,
            entry = options?.let { AccountEntry(it.named, it.legacy) },
            entryUnavailable = options == null,
        )
    }

    fun retryAccounts() {
        if (!ui.entryUnavailable || session != null) return
        val ticket = ++generation
        ui = PhoneState(lockGeneration = ticket)
        viewModelScope.launch {
            val profile = signedOut(ticket)
            if (ticket == generation) ui = profile
        }
    }

    fun selectForm(form: AccountForm) {
        val entry = ui.entry ?: return
        if (session != null || ui.unlocking || linking.joinView != null) return
        ui = PhoneState(lockGeneration = ++generation, entry = entry.select(form))
    }

    // Never retain a presence indicator from a retired network while Rust
    // drains connections or reopens the offline store.
    private fun leaveNetwork(next: NetworkState) {
        linking.stopInvite()
        ui = ui.copy(
            network = next,
            people = ui.people.filter { it.hasHistory || it.hasDraft || it.accountId == ui.me?.accountId }.map { it.copy(nearby = false) },
            peer = ui.peer?.copy(nearby = false),
        )
    }

    private fun report(owner: MobileSession, error: Exception, message: Int) {
        if (error is CancellationException) throw error
        if (owner === session) ui = ui.copy(problem =
            if (error is MobileException.Conflict) R.string.error_conflict
            else message)
    }

    fun unlock(name: String?, alias: String?, password: String, proof: String?) {
        val entry = ui.entry ?: return
        if (session != null || ui.unlocking || linking.joinView != null) return
        if ((entry.form == AccountForm.Create) != (name != null) ||
            (entry.form == AccountForm.Unlock) != (alias == null)) return
        val ticket = ++generation
        ui = ui.copy(unlocking = true, problem = null)
        viewModelScope.launch {
            var opened: MobileSession? = null
            try {
                val me = withContext(io + NonCancellable) {
                    when {
                        name != null -> MobileSession.register(root.absolutePath, checkNotNull(alias), password, name)
                        alias != null -> MobileSession.signIn(root.absolutePath, alias, password, proof)
                        else -> MobileSession.open(root.absolutePath, password, null)
                    }.also { opened = it }.identity()
                }
                if (ticket != generation) return@launch
                val owner = checkNotNull(opened)
                session = owner
                opened = null
                ui = PhoneState(lockGeneration = ticket, me = me)
                profile.resumePicker()
                security.resumeDestination()
                refreshes.trySend(owner)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                val profile = signedOut(ticket)
                if (ticket == generation) ui = ui.copy(
                    entry = profile.entry?.let {
                        if (it.named == entry.named && it.legacy == entry.legacy) entry else it
                    },
                    entryUnavailable = profile.entryUnavailable,
                    unlocking = false,
                    secondFactor = error is MobileException.SecondFactor,
                    problem = when {
                        error is MobileException.SecondFactor -> R.string.error_factor
                        error is MobileException.AccountExists -> R.string.error_existing
                        name != null -> R.string.error_create
                        else -> R.string.error_unlock
                    },
                )
            } catch (_: LinkageError) {
                if (ticket == generation) ui = ui.copy(unlocking = false, problem = R.string.error_engine)
            } finally {
                opened?.let { withContext(io + NonCancellable) { retire(it) } }
            }
        }
    }

    fun permissionDenied() {
        if (session == null) {
            ui = ui.copy(problem = R.string.error_lan)
        } else stopDiscovery(NetworkState.Denied)
    }

    fun startDiscovery() {
        val owner = session ?: return
        if (wifi != null) {
            if (ui.network == NetworkState.Active) viewModelScope.launch {
                try { withContext(io) { owner.rescan() } }
                catch (error: Exception) { report(owner, error, R.string.error_nearby) }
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
        if (switching.busy) return lock()
        switching.reset()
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
                            override fun devicesChanged() { linking.devicesChanged(owner) }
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
        if (switching.busy) return lock()
        switching.reset()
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

    fun chooseAppearance(field: AppearanceField, value: String?) {
        val owner = session ?: return
        val current = ui.me ?: return
        if (ui.changingAppearance) return
        val token = ++appearanceRevision
        ui = ui.copy(changingAppearance = true, problem = null)
        viewModelScope.launch {
            try {
                val next = withContext(io) { owner.setAppearance(current.accountId, field, value) }
                if (session === owner && token == appearanceRevision) {
                    ui = ui.copy(appearance = next, appearanceUnavailable = false)
                }
            } catch (error: Exception) {
                report(owner, error, R.string.error_appearance)
            } finally {
                if (session === owner && token == appearanceRevision) {
                    ui = ui.copy(changingAppearance = false)
                    refreshes.trySend(owner)
                }
            }
        }
    }

    fun visibility(invisible: Boolean) {
        val owner = session ?: return
        viewModelScope.launch {
            try {
                val me = withContext(io) { owner.setInvisible(invisible); owner.identity() }
                if (owner === session) ui = ui.copy(me = me)
            } catch (error: Exception) { report(owner, error, R.string.error_visibility) }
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
                    report(owner, error, R.string.error_chat_open)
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
        } catch (error: Exception) { report(owner, error, R.string.error_draft) }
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
        if (ui.sending || !ui.composer.valid || (ui.network != NetworkState.Active && peer.accountId != ui.me?.accountId)) return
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
                    report(owner, error, R.string.error_retry_send)
                }
            }
        }
    }

    fun dismissProblem() { ui = ui.copy(problem = null) }

    fun lock() = finishSession(null, null)

    private fun finishSession(alias: String?, reason: Int?) {
        if (ui.entry == null && session == null) return
        val ticket = ++generation
        ++screen
        ++networkRevision
        val current = ui
        profile.close()
        security.close()
        switching.reset()
        linking.reset()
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
            val profile = signedOut(ticket)
            if (ticket == generation) ui = profile.copy(
                suggestedLogin = alias,
                problem = if (success) reason else R.string.error_finish,
            )
        }
    }

    private fun retire(owner: MobileSession): Boolean {
        return try { owner.lock(); true } catch (_: Exception) { false } finally { owner.close() }
    }

    override fun onCleared() {
        profile.clear()
        security.clear()
        if (session != null || linking.joinView != null) lock()
        refreshes.close()
        super.onCleared()
    }
}
