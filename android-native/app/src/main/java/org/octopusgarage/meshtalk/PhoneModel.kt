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

internal data class DirectoryPage(
    val nearby: Boolean = false,
    val first: String? = null,
    val previous: String? = null,
    val next: String? = null,
    val start: Int = 0,
    val total: Int = 0,
    val loading: Boolean = false,
)

internal data class PhoneState(
    val lockGeneration: Long = 0L,
    val entry: AccountEntry? = null,
    val entryUnavailable: Boolean = false,
    val deviceUnlock: Boolean = false,
    val rekeyed: Boolean = false,
    val restored: Boolean = false,
    val unlocking: Boolean = false,
    val suggestedLogin: String? = null,
    val secondFactor: Boolean = false,
    val me: PhoneIdentity? = null,
    val appearance: PhoneAppearance? = null,
    val changingAppearance: Boolean = false,
    val appearanceUnavailable: Boolean = false,
    val network: NetworkState = NetworkState.Off,
    val discoveryMode: DiscoveryMode = DiscoveryMode.Manual,
    val savingDiscovery: Boolean = false,
    val lockDelay: LockDelay = LockDelay.Immediate,
    val savingLockDelay: Boolean = false,
    val directory: DirectoryPage = DirectoryPage(),
    val people: List<Person> = emptyList(),
    val unreadFull: Boolean = false,
    val favoriteRevision: ULong = 0uL,
    val openingMatch: ChatMatch? = null,
    val peer: Person? = null,
    val timeline: Timeline = Timeline(),
    val composer: Composer = Composer(),
    val changedDraft: Boolean = false,
    val pendingSend: PendingSend? = null,
    val loading: Boolean = false,
    val sending: Boolean = false,
    val problem: Int? = null,
) {
    val messages get() = timeline.messages
    val staging get() = sending && pendingSend == null
    val editable get() = !loading && !staging
    val saveOnExit get() = editable && changedDraft
}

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
    val live = LiveMessaging(app, ::lock)
    val alerts = MessageAlerts(app, viewModelScope, io, {
        if (live.covered) lock() else live.clear()
    }) {
        session?.takeIf { ui.network == NetworkState.Active }
    }
    val groups = GroupController(viewModelScope, io, { session }, { readable() }) { refreshes.trySend(it) }
    private var generation = 0L
    val archives = ArchiveController(
        app, viewModelScope, io, { session == null && !ui.unlocking && linking.joinView == null },
    ) { alias ->
        val ticket = ++generation
        ui = PhoneState(lockGeneration = ticket)
        viewModelScope.launch {
            val profile = signedOut(ticket)
            if (ticket == generation) ui = profile.copy(suggestedLogin = alias, restored = true)
        }
    }
    private var screen = 0L
    private var deferredPage: Long? = null
    @Volatile private var networkRevision = 0L
    private var appearanceRevision = 0L
    private var wifi: WifiDiscovery? = null
    private var foregroundLan: Boolean? = null
    private val away = QuickReturn(app, viewModelScope, ::lock)
    private fun readable() = foregroundLan != null && !away.covered && !live.covered
    private var resumeNearby = false
    private var save: Job? = null
    private val messageAccess = MessageAccess(io, { session }) { refreshes.trySend(it) }
    val reveals = protectedMessages(messageAccess)
    val timers = TextTimerStore(messageAccess)
    val favorites = FavoriteController(messageAccess)
    val followUps = FollowUpController(messageAccess)
    val forwarding = ForwardController(messageAccess)
    val drive = DriveController(app, viewModelScope, io, { session }, { ui.me })
    val files = AttachmentController(app, viewModelScope, io, { session }, { ui.me }) { refreshes.trySend(it) }
    val transfers = TransferBrowser(MessageAccess(io, {
        session?.takeIf { readable() && ui.peer == null && groups.view == null && !switching.busy }
    }) {}, files)
    val shares = ShareController(viewModelScope, messageAccess, { ui.me }, files)
    val reactions = ReactionReader(io) { account ->
        session?.takeIf { ui.peer?.accountId == account }
    }
    val profile = ProfileController(app, viewModelScope, io, { session }, { ui.me }) { refreshes.trySend(it) }
    val security = SecurityController(app, viewModelScope, io, { session }, { ui.me },
        { reason -> finishSession(null, reason, rekeyed = reason == null) }) { refreshes.trySend(it) }
    val switching = AccountSwitchController(viewModelScope, io, { session }, { ui.me?.accountId }) {
        alias, reason -> finishSession(alias, reason)
    }
    val contactDirectory = ContactDirectory(messageAccess, active = {
        readable() && !switching.busy && ui.me != null
    }, selection = { id ->
        val me = ui.me
        if (me == null || ui.peer?.accountId != id || ui.loading || ui.sending || ui.pendingSend != null ||
            groups.view != null) null
        else ui.timeline.contactSelection(ui.lockGeneration, me.accountId, me.deviceId, id)
    })
    val personalPermissions = PersonalPermissions(messageAccess) {
        readable() && !switching.busy && ui.me != null
    }
    val history = HistoryMaintenance(viewModelScope, messageAccess, {
        session?.takeIf { readable() && !switching.busy }
    }) { refreshes.trySend(it) }
    val localHistory = LocalHistory(messageAccess, selection = { target ->
        val group = groups.view
        val page = when {
            !readable() || switching.busy || ui.me == null -> null
            group != null -> group.timeline.takeIf {
                group.id == target && group.info?.role?.readable == true && group.info.temporary == null &&
                    !group.loading && !group.saving && group.pending.isEmpty()
            }
            ui.peer?.accountId == target && !ui.loading && !ui.sending && ui.pendingSend == null -> ui.timeline
            else -> null
        }
        page?.clearRequest(ui.lockGeneration, target)
    }) { target ->
        if (groups.view != null) groups.invalidateHistory(target)
        else {
            deferredPage = null
            ui = ui.copy(timeline = Timeline(), openingMatch = null)
        }
    }
    private fun selectedPage(source: String): Timeline? {
        val group = groups.view
        return when {
            !readable() || switching.busy -> null
            group != null -> group.timeline.takeIf {
                group.id == source && group.info?.role?.active == true && group.info.temporary == null
            }
            ui.peer?.accountId == source -> ui.timeline
            else -> null
        }
    }
    val clipboard = MessageClipboard(app, messageAccess, ::selectedPage)
    val translations = ChatTranslations(messageAccess, ::selectedPage, editor = { source ->
        val group = groups.view
        when {
            selectedPage(source) == null -> null
            group != null -> group.editor.takeUnless { group.saving || group.loading }
            ui.editable && !ui.sending -> ui.composer
            else -> null
        }
    }, generation = { ui.lockGeneration })
    val linking = LinkingController(app, viewModelScope, io, { session }, { refreshes.trySend(it) }) { alias ->
        val ticket = ++generation
        ui = PhoneState(lockGeneration = ticket)
        viewModelScope.launch {
            val profile = signedOut(ticket)
            if (ticket == generation) ui = profile.copy(suggestedLogin = alias)
        }
    }

    val calls = DirectCalls(app, viewModelScope, io, {
        session?.takeIf { ui.network == NetworkState.Active && !switching.busy }
    }, { owner, error ->
        report(owner, error, R.string.call_history_error)
    }, live::incoming) {
        drive.view == null && files.view == null && security.view == null && switching.view == null &&
            profile.view == null && linking.devicesView == null && linking.joinView == null
    }

    init {
        viewModelScope.launch {
            val profile = signedOut(0)
            if (generation == 0L) ui = profile
            for (owner in refreshes) {
                if (session !== owner || switching.busy || away.covered) continue
                val selection = screen
                val revision = networkRevision
                if (live.covered) {
                    if (ui.network != NetworkState.Active) continue
                    try {
                        val inbox = withContext(io) { owner.notificationInbox() }
                        if (session !== owner || revision != networkRevision || switching.busy) continue
                        calls.receive(owner, inbox.callSignals)
                        alerts.receive(inbox, null)
                        if (inbox.more) refreshes.trySend(owner)
                    } catch (error: Exception) {
                        if (error is CancellationException) throw error
                        if (session === owner && revision == networkRevision && live.covered) lock()
                    }
                    continue
                }
                val peer = ui.peer
                val directory = ui.directory
                val page = ui.timeline.takeUnless { ui.loading || it.busy }
                if (peer != null && page == null) deferredPage = selection
                val preferences = appearanceRevision
                // Retry a damaged file on an explicit edit or the next unlock,
                // never on each incoming message.
                val readingAppearance = !ui.changingAppearance && !ui.appearanceUnavailable
                val watched = security.watchedEditor()
                try {
                    var appearance: PhoneAppearance? = null
                    var expired = false
                    val (inbox, rows, identity) = withContext(io) {
                        val inbox = owner.inboxPage(directory.nearby, directory.first, peer?.accountId)
                        expired = watched?.isClosed() == true
                        if (readingAppearance) {
                            try { appearance = owner.appearance() } catch (_: MobileException) {
                                // Failure of a preference file cannot lock the user out of chat.
                            }
                        }
                        val timeline = if (peer != null && page != null && !inbox.selectedExcluded) {
                            page.load { owner.messageWindow(peer.accountId, it) }
                        } else null
                        Triple(inbox, timeline, owner.identity())
                    }
                    if (session !== owner || revision != networkRevision || switching.busy) continue
                    calls.receive(owner, inbox.callSignals)
                    calls.meetings.receive(owner, inbox.voiceSignals)
                    if (session !== owner || revision != networkRevision || switching.busy) continue
                    alerts.receive(inbox, if (readable()) ui.peer?.accountId ?: groups.view?.id else null)
                    if (live.covered || away.covered || session !== owner) {
                        if (inbox.more) refreshes.trySend(owner)
                        continue
                    }
                    followUps.invalidate?.invoke()
                    files.stickers.invalidate?.invoke()
                    if (inbox.favoriteRevision != ui.favoriteRevision) files.favoritesChanged(owner)
                    ui = if (directory === ui.directory) ui.copy(
                        people = inbox.people, me = identity, unreadFull = inbox.unreadFull,
                        favoriteRevision = inbox.favoriteRevision,
                        directory = directory.copy(
                            previous = inbox.previous, next = inbox.next, loading = false,
                            start = inbox.start.toInt(), total = inbox.total.toInt(),
                        ),
                    ) else ui.copy(me = identity)
                    if (watched != null && expired) security.invalidate(watched)
                    if (preferences == appearanceRevision && readingAppearance) {
                        ui = ui.copy(
                            appearance = appearance ?: ui.appearance,
                            appearanceUnavailable = appearance == null,
                            problem = ui.problem ?: if (appearance == null) R.string.error_appearance else null,
                        )
                    }
                    if (linking.devicesView != null) linking.devicesChanged(owner)
                    if (switching.view?.sources?.isEmpty() == true && inbox.hasNearby) {
                        switching.scan()
                    }
                    if (selection == screen && peer != null && inbox.selectedExcluded) {
                        // A linked removal closes the same screen as a local
                        // one. Preserve unsent drafts through the normal exit.
                        back()
                    } else if (selection == screen && peer != null) {
                        val current = rows?.takeIf { ui.timeline === page }
                        ui = ui.copy(
                            timeline = current ?: ui.timeline,
                            problem = if (current?.missing == true) R.string.missing_message else ui.problem,
                            peer = inbox.selected?.takeIf { it.accountId == peer.accountId }
                                ?: peer.copy(nearby = false),
                        )
                    }
                    if (inbox.more) refreshes.trySend(owner)
                    groups.refresh(owner)
                } catch (error: Exception) {
                    if (owner === session && directory === ui.directory) {
                        ui = ui.copy(directory = directory.copy(loading = false))
                    }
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
            deviceUnlock = options?.named == true && android.os.Build.VERSION.SDK_INT >= 30 &&
                DeviceCredential.configured(root),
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
        archives.close()
        ui = PhoneState(lockGeneration = ++generation, entry = entry.select(form), deviceUnlock = ui.deviceUnlock)
    }

    // Never retain a presence indicator from a retired network while Rust
    // drains connections or reopens the offline store.
    private fun leaveNetwork(next: NetworkState) {
        linking.stopInvite()
        ui = ui.copy(
            network = next,
            people = ui.people.filter { it.hasHistory || it.hasDraft || it.hasPendingSend || it.accountId == ui.me?.accountId }.map { it.copy(nearby = false) },
            peer = ui.peer?.copy(nearby = false),
        )
    }

    private fun report(owner: MobileSession, error: Exception, message: Int) {
        if (error is CancellationException) throw error
        if (owner === session) ui = ui.copy(problem =
            if (error is MobileException.Conflict) R.string.error_conflict
            else message)
    }

    fun unlock(name: String?, alias: String?, password: String, proof: String?) =
        signIn(name, alias, password, proof, null)

    fun unlockOnDevice(ticket: Long, alias: String, proof: String?, credential: DevicePassword) {
        if (ui.lockGeneration != ticket || ui.entry?.form != AccountForm.SignIn || !ui.deviceUnlock) return
        signIn(null, alias, credential.password, proof, credential.binding)
    }

    private fun signIn(
        name: String?, alias: String?, password: String, proof: String?, binding: DeviceUnlockBinding?,
    ) {
        val entry = ui.entry ?: return
        if (session != null || ui.unlocking || linking.joinView != null) return
        if ((entry.form == AccountForm.Create) != (name != null) ||
            (entry.form == AccountForm.Unlock) != (alias == null)) return
        archives.close()
        val ticket = ++generation
        ui = ui.copy(unlocking = true, problem = null)
        viewModelScope.launch {
            var opened: MobileSession? = null
            try {
                val (me, mode, delay) = withContext(io + NonCancellable) {
                    val identity = when {
                        name != null -> MobileSession.register(root.absolutePath, checkNotNull(alias), password, name)
                        binding != null -> MobileSession.signInOnDevice(
                            root.absolutePath, checkNotNull(alias), password, proof, binding,
                        )
                        alias != null -> MobileSession.signIn(root.absolutePath, alias, password, proof)
                        else -> MobileSession.open(root.absolutePath, password, null)
                    }.also { opened = it }.identity()
                    Triple(identity, DiscoveryConsent(root, identity).read(), ReturnConsent(root, identity).read())
                }
                if (ticket != generation) return@launch
                val owner = checkNotNull(opened)
                session = owner
                opened = null
                ui = PhoneState(lockGeneration = ticket, me = me, discoveryMode = mode, lockDelay = delay)
                resumeNearby = mode == DiscoveryMode.AfterUnlock
                profile.resumePicker()
                groups.photos.resume(me)
                security.resumeDestination()
                files.resumePicker()
                drive.resumePicker()
                refreshes.trySend(owner)
                history.reschedule()
                resumeDiscovery()
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                val profile = signedOut(ticket)
                if (ticket == generation) ui = ui.copy(
                    entry = profile.entry?.let {
                        if (it.named == entry.named && it.legacy == entry.legacy) entry else it
                    },
                    entryUnavailable = profile.entryUnavailable,
                    deviceUnlock = profile.deviceUnlock,
                    unlocking = false,
                    secondFactor = error is MobileException.SecondFactor,
                    problem = when {
                        error is MobileException.SecondFactor -> R.string.error_factor
                        binding != null -> R.string.biometric_unavailable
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

    // null means the activity is paused. A rotation or a permission window
    // must never restart a connection the user explicitly stopped.
    fun foregroundAccess(allowed: Boolean?) {
        foregroundLan = allowed
        if (allowed == null && live.covered) {
            if (!live.cover(calls.view?.phase == CallPhase.Incoming)) return lock()
        }
        if (allowed != null && live.enabled && (!allowed || !live.allowed())) return lock()
        reveals.foreground(allowed != null && !live.covered)
        if (allowed != null && away.covered) {
            val entry = away.finish() ?: return lock()
            resumeNearby = entry.nearby && ui.discoveryMode == DiscoveryMode.AfterUnlock
            session?.let { refreshes.trySend(it) }
        }
        history.reschedule()
        resumeDiscovery()
        if (allowed == true && readable()) routeNotification()
    }

    fun toggleLive() {
        if (live.enabled) {
            if (live.covered) lock() else live.clear()
        } else if (readable() && foregroundLan == true && ui.network == NetworkState.Active &&
            alerts.mode == AlertMode.Enabled && !live.start()
        ) {
            ui = ui.copy(problem = R.string.message_alert_blocked)
        }
    }

    fun verifyReturn(password: String, proof: String?) {
        val owner = session ?: return
        if (foregroundLan != true || !live.allowed()) return lock()
        val ticket = live.verify() ?: return
        viewModelScope.launch {
            val valid = try {
                withContext(io) { owner.verifyMessagingReturn(password, proof) }
                true
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                false
            }
            if (owner !== session || foregroundLan != true) return@launch
            if (!live.allowed()) return@launch lock()
            if (!live.complete(ticket, valid)) return@launch
            reveals.foreground(true)
            history.reschedule()
            refreshes.trySend(owner)
            routeNotification()
        }
    }

    private fun routeNotification() {
        val destination = alerts.destination() ?: return
        val owner = session ?: return
        val revision = networkRevision
        val selection = screen
        val group = groups.view
        fun eligible() = readable() && foregroundLan == true && owner === session && selection == screen &&
            revision == networkRevision && alerts.mode == AlertMode.Enabled && ui.network == NetworkState.Active &&
            group === groups.view && group?.unsaved == null && ui.pendingSend == null && ordinaryChat() &&
            calls.view == null && calls.meetings.view == null && ui.peer?.accountId != destination && group?.id != destination
        if (!eligible()) return
        viewModelScope.launch {
            val target = try { withContext(io) { owner.notificationTarget(destination) } }
            catch (error: Exception) {
                if (error is CancellationException) throw error
                return@launch
            }
            if (!eligible()) return@launch
            if (ui.peer != null) back()
            if (group != null) groups.reset()
            if (target == null) groups.open(destination) else open(target)
        }
    }

    // A lifecycle-aware collector may still have the last foreground state
    // when the deadline fired during onStop. Never draw a retired generation.
    fun canDisplay(state: PhoneState) = !away.covered && !live.covered && state.lockGeneration == ui.lockGeneration

    private fun ordinaryChat() = session != null && !ui.savingLockDelay &&
        !ui.savingDiscovery && !ui.sending && !ui.loading && !ui.timeline.busy &&
        drive.view == null && files.view == null && security.view == null && switching.view == null && profile.view == null &&
        linking.devicesView == null && linking.joinView == null &&
        archives.view == null && shares.review == null && groups.view?.let {
            !it.saving && !it.creating && !groups.photos.picking && it.info?.temporary == null
        } != false

    fun leaveApp() {
        reveals.foreground(false)
        foregroundLan = null
        history.reschedule()
        if (calls.meetings.view != null || !ordinaryChat()) return lock()
        if (live.enabled) {
            val incoming = calls.view?.phase == CallPhase.Incoming
            if ((calls.view != null && !incoming) || alerts.mode != AlertMode.Enabled ||
                !live.cover(incoming)) return lock()
            return
        }
        if (calls.view != null || ui.lockDelay != LockDelay.Short ||
            !away.begin(ui.network == NetworkState.Active)) return lock()
        stopDiscovery()
    }

    // Only a still visible call indicator may retain this exact session.
    // A delayed dismissal must never lock a new account or connection.
    fun hiddenCallLock(): () -> Unit {
        val owner = generation
        return { if (generation == owner && foregroundLan == null) lock() }
    }

    fun stopped() {
        if (live.covered) return
        if (live.enabled) return leaveApp()
        // A stop alone cannot start or extend a return window.
        if (!away.valid()) lock()
    }

    fun incomingShare() {
        if (away.covered || live.covered) lock()
    }

    fun delayLock(enabled: Boolean) {
        val owner = session ?: return
        val me = ui.me ?: return
        if (ui.savingLockDelay || away.covered) return
        ui = ui.copy(savingLockDelay = true, problem = ui.problem?.takeUnless { it == R.string.lock_delay_error })
        viewModelScope.launch {
            val (saved, mode) = withContext(io) { ReturnConsent(root, me).update(enabled) }
            if (session !== owner) return@launch
            ui = ui.copy(lockDelay = mode, savingLockDelay = false,
                problem = if (saved) ui.problem else R.string.lock_delay_error)
        }
    }

    private fun resumeDiscovery() {
        val allowed = foregroundLan ?: return
        if (session == null) return
        if (!allowed && (resumeNearby || wifi != null)) {
            permissionDenied()
        } else if (allowed && resumeNearby && ui.network == NetworkState.Off) {
            startDiscovery()
        }
    }

    fun discoverAfterUnlock(enabled: Boolean) {
        val owner = session ?: return
        val me = ui.me ?: return
        if (ui.savingDiscovery || enabled && ui.network != NetworkState.Active) return
        ui = ui.copy(savingDiscovery = true, problem = ui.problem?.takeUnless { it == R.string.discovery_save_error })
        viewModelScope.launch {
            val (saved, mode) = withContext(io) { DiscoveryConsent(root, me).update(enabled) }
            if (session !== owner) return@launch
            ui = ui.copy(discoveryMode = mode, savingDiscovery = false,
                problem = if (saved) ui.problem else R.string.discovery_save_error)
        }
    }

    fun permissionDenied() {
        if (session == null) {
            ui = ui.copy(problem = R.string.error_lan)
        } else stopDiscovery(NetworkState.Denied)
    }

    fun startDiscovery() {
        val owner = session ?: return
        if (away.covered || live.covered) return
        resumeNearby = false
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
        calls.reset()
        if (switching.busy) return lock()
        val keepAlerts = live.ready && alerts.mode == AlertMode.Enabled
        if (keepAlerts) {
            if (!live.allowed()) return lock()
            alerts.changeNetwork()
        } else if (alerts.mode != AlertMode.Off) alerts.disable()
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
                            override fun filesChanged() { files.filesChanged(owner) }
                        }).let { me ->
                            // Never carry permission to advertise on routed interfaces
                            // across a Wi-Fi address or interface change.
                            val local = if (me.offices.enabled) owner.setOfficePolicy(noOfficeAccess()) else me
                            if (local.routed) owner.setRoutedDiscovery(false) else local
                        }.also {
                            check(it.connected)
                            if (keepAlerts) owner.setMessageAlerts(true)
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
        if (live.covered) return lock()
        live.clear()
        resumeNearby = false
        calls.reset()
        val owner = session ?: return
        if (switching.busy) return lock()
        alerts.reset()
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

    suspend fun setRoutedDiscovery(enabled: Boolean) = discoveryAction { owner ->
        owner.setRoutedDiscovery(enabled)
    }

    suspend fun setOfficePolicy(policy: OfficePolicy) = discoveryAction { owner ->
        owner.setOfficePolicy(policy)
    }

    suspend fun availableOffices(): List<OfficeSummary>? {
        val owner = session ?: return null
        val revision = networkRevision
        if (ui.network != NetworkState.Active) return null
        return try {
            withContext(io) { owner.availableOffices() }
                .takeIf { owner === session && revision == networkRevision }
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            null
        }
    }

    suspend fun findDevice(address: String) = discoveryAction { owner ->
        owner.findDevice(address)
        null
    }

    private suspend fun discoveryAction(action: (MobileSession) -> PhoneIdentity?): Boolean {
        val owner = session ?: return false
        val revision = networkRevision
        if (ui.network != NetworkState.Active) return false
        return try {
            val identity = withContext(io) {
                // A request queued behind a file operation can outlive the network.
                check(revision == networkRevision)
                action(owner)
            }
            if (session !== owner || revision != networkRevision) return false
            if (identity != null) ui = ui.copy(me = identity)
            true
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            false
        } finally {
            if (session === owner && revision == networkRevision) refreshes.trySend(owner)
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

    // A wake racing the first read or a page turn must survive the inbox
    // acknowledgement. Coalesce it once and never poll while the page is busy.
    private fun replayDeferredPage(owner: MobileSession, selection: Long) {
        if (session === owner && selection == screen && deferredPage == selection) {
            deferredPage = null
            refreshes.trySend(owner)
        }
    }

    fun browse(nearby: Boolean, first: String? = null) {
        val owner = session ?: return
        if (ui.peer != null) return
        ui = ui.copy(
            directory = DirectoryPage(nearby, first, loading = true),
            people = emptyList(),
        )
        refreshes.trySend(owner)
    }

    fun open(peer: Person, match: ChatMatch? = null, followUp: String? = null) {
        val owner = session ?: return
        if (match != null && match.id != peer.accountId) return
        val selection = ++screen
        ui = ui.copy(peer = peer, timeline = Timeline(), composer = Composer(), changedDraft = false,
            pendingSend = null, sending = false, loading = true, problem = null, openingMatch = match)
        viewModelScope.launch {
            try {
                val (pending, page, draft) = withContext(io) {
                    val pending = owner.pendingSend(peer.accountId)
                    val draft = owner.draft(peer.accountId)
                    val target = followUp ?: match?.matches?.ids?.firstOrNull()
                    val page = Timeline().load(target, target != null) { owner.messageWindow(peer.accountId, it) }
                    val shown = if (page.missing) Timeline(window = owner.messageWindow(peer.accountId, null), missing = true) else page
                    Triple(pending, shown, draft)
                }
                if (owner !== session || selection != screen) return@launch
                ui = ui.copy(timeline = page, loading = false, pendingSend = pending,
                    problem = if (page.missing) R.string.missing_message else ui.problem,
                    composer = Composer.open(draft, pending))
            } catch (error: Exception) {
                if (selection == screen) {
                    ui = ui.copy(peer = null, loading = false, openingMatch = null)
                    report(owner, error, R.string.error_chat_open)
                }
            } finally {
                replayDeferredPage(owner, selection)
            }
        }
    }

    fun consumedMatch() { ui = ui.copy(openingMatch = null) }

    suspend fun contactProfile(account: String): ContactProfile? {
        if (ui.peer?.accountId != account) return null
        val selection = screen
        return messageAccess(false) { it.contactProfile(account) }?.takeIf {
            screen == selection && it.accountId == account && ui.peer?.accountId == account
        }
    }

    suspend fun verification(account: String): ContactVerification? {
        if (ui.peer?.accountId != account) return null
        return messageAccess(false) { it.contactVerification(account) }
    }

    suspend fun verifyDevice(account: String, expected: String?, replacement: String?): Boolean {
        if (ui.peer?.accountId != account) return false
        return messageAccess(true) { it.changeVerification(account, expected, replacement) } != null
    }

    suspend fun editContact(account: String, expected: ContactLabel, pinned: Boolean, alias: String): Boolean {
        val owner = session ?: return false
        val selection = screen
        if (ui.peer?.accountId != account || ui.peer?.label != expected) return false
        return try {
            withContext(io) { owner.editContact(account, expected, pinned, alias) }
            owner === session && selection == screen
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: MobileException) {
            false
        } finally {
            if (owner === session) refreshes.trySend(owner)
        }
    }

    fun eraseLocalText(account: String, id: String) =
        changeMessage(account, id, R.string.erase_failed, erase = true) { it.eraseLocalText(account, id) }

    fun react(account: String, id: String, emoji: String, remove: Boolean) =
        changeMessage(account, id, R.string.reaction_failed) { it.reactText(account, id, emoji, remove) }

    fun recall(account: String, id: String) =
        changeMessage(account, id, R.string.recall_failed, recall = true) { it.recallText(account, id) }

    private fun changeMessage(
        account: String, id: String, errorText: Int, erase: Boolean = false,
        recall: Boolean = false, change: (MobileSession) -> Unit,
    ) {
        val owner = session ?: return
        val selection = screen
        if (ui.peer?.accountId != account || ui.loading || ui.timeline.busy) return
        if (ui.messages.none { it.id == id && !it.unavailable }) return
        val waiting = ui.timeline.copy(busy = true)
        ui = ui.copy(timeline = waiting)
        viewModelScope.launch {
            var committed = false
            try {
                withContext(io) { change(owner) }
                committed = true
            } catch (error: Exception) {
                if (selection == screen) report(owner, error, errorText)
            } finally {
                // Suppression can outlive a failed physical cleanup. Drop the
                // old body until a current projection is available again.
                if (owner === session && selection == screen && ui.timeline === waiting) {
                    val updated = when {
                        erase -> waiting.afterErasing(id)
                        recall && committed -> waiting.afterRecall(id)
                        else -> waiting.copy(busy = false)
                    }
                    ui = ui.copy(timeline = updated)
                    deferredPage = null
                }
                if (owner === session) refreshes.trySend(owner)
            }
        }
    }

    suspend fun searchChats(
        query: String, first: SearchPosition, contacts: Boolean, progress: (SearchHit) -> Unit,
    ): SearchCut? {
        val owner = session ?: return null
        val selection = screen
        fun active() = session === owner && selection == screen && ui.peer == null &&
            groups.view?.id == null && !away.covered && !live.covered && !switching.busy
        return try {
            searchWindow(query, first, contacts, ::active,
                accounts = { cursor -> withContext(io) {
                    if (contacts) owner.contactTargets(cursor) else owner.searchTargets(cursor)
                } },
                groups = { after -> withContext(io) { owner.groups(after) } },
                find = { target -> withContext(io) {
                    try {
                        when (target) {
                            is SearchTarget.Account -> owner.findMessages(target.id, query)
                            is SearchTarget.Group -> owner.findGroupMessages(target.id, query)
                        }
                    } catch (_: MobileException.ChatEnded) { null }
                } }, progress = progress)
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            if (active()) report(owner, error, R.string.error_search_chat)
            null
        }
    }

    suspend fun markVisible(account: String, ids: List<String>) {
        if (!readable()) return
        val owner = session ?: return
        val selection = screen
        if (ui.peer?.accountId != account || ui.loading || ui.timeline.busy) return
        val observed = ui.messages.filter { it.unread && !it.mine && !it.unavailable && it.id in ids }.map { it.id }
        if (observed.isEmpty()) return
        try {
            withContext(io) { owner.markVisible(account, observed) }
        } catch (error: Exception) {
            if (selection == screen) report(owner, error, R.string.error_mark_read)
        } finally {
            if (session === owner) refreshes.trySend(owner)
        }
    }

    suspend fun findMessages(query: String): MessageMatches? {
        val owner = session ?: return null
        val peer = ui.peer ?: return null
        val selection = screen
        return try {
            val response = withContext(io) { owner.findMessages(peer.accountId, query) }
            response.takeIf { owner === session && selection == screen }
        } catch (error: Exception) {
            if (selection == screen) report(owner, error, R.string.error_search_chat)
            null
        }
    }

    fun earlier() {
        if (ui.timeline.hasEarlier) ui.messages.firstOrNull()?.let { navigate(it.id, false) }
    }

    fun later() {
        if (ui.timeline.hasLater) ui.messages.lastOrNull()?.let { navigate(it.id, false) }
    }

    fun jumpTo(id: String) = navigate(id, true)
    fun refreshTimeline() { session?.let { refreshes.trySend(it) } }
    fun latest() = navigate(null, true)

    private fun navigate(anchor: String?, scroll: Boolean) {
        val owner = session ?: return
        val peer = ui.peer ?: return
        if (ui.loading || ui.timeline.busy) return
        val selection = screen
        val waiting = ui.timeline.copy(busy = true)
        ui = ui.copy(timeline = waiting)
        viewModelScope.launch {
            try {
                val result = withContext(io) {
                    waiting.load(anchor, scroll) { owner.messageWindow(peer.accountId, it) }
                }
                if (owner === session && selection == screen && ui.timeline === waiting) {
                    ui = ui.copy(
                        timeline = result,
                        problem = if (result.missing) R.string.missing_message else ui.problem,
                    )
                }
            } catch (error: Exception) {
                if (owner === session && selection == screen && ui.timeline === waiting) {
                    ui = ui.copy(timeline = waiting.copy(busy = false))
                    report(owner, error, R.string.error_chat_refresh)
                }
            } finally {
                replayDeferredPage(owner, selection)
            }
        }
    }

    fun edit(next: Composer) {
        val owner = session ?: return
        val peer = ui.peer ?: return
        if (!ui.editable || ui.composer == next || next.text.toByteArray().size > Composer.MAX_BYTES) return
        ui = ui.copy(composer = next, changedDraft = true)
        save?.cancel()
        save = viewModelScope.launch {
            delay(300)
            persist(owner, peer, next)
        }
    }

    private suspend fun persist(owner: MobileSession, peer: Person, draft: Composer) {
        try {
            withContext(io) { draft.persist(owner, peer.accountId) }
        } catch (error: Exception) { report(owner, error, R.string.error_draft) }
    }

    fun back() {
        val owner = session ?: return
        val peer = ui.peer ?: return
        val pending = ui.composer
        val shouldSave = ui.saveOnExit
        ++screen
        save?.cancel()
        ui = ui.copy(peer = null, timeline = Timeline(), composer = Composer(), changedDraft = false,
            pendingSend = null, loading = false, sending = false, openingMatch = null)
        viewModelScope.launch {
            if (shouldSave) persist(owner, peer, pending)
            refreshes.trySend(owner)
        }
    }

    fun send(durationMs: ULong?) {
        val owner = session ?: return
        val peer = ui.peer ?: return
        val selection = screen
        if (ui.loading || ui.sending || ui.pendingSend != null || !ui.composer.valid) return
        save?.cancel()
        val request = ui.composer.submit(durationMs)
        val dirty = ui.changedDraft
        ui = ui.copy(composer = request, sending = true, problem = null)
        viewModelScope.launch {
            var persisted = false
            try {
                val id = checkNotNull(request.requestId)
                val protection = request.protection
                if (protection != null) {
                    // Keep the only copy in the editor until Core accepts it.
                    // A failed send must not create an unprotected review bubble.
                    withContext(io) {
                        if (dirty) request.persist(owner, peer.accountId)
                        persisted = true
                        owner.sendProtected(peer.accountId, request.text, request.replyTo, id,
                            request.expiresAtMs, protection)
                    }
                    if (owner === session && selection == screen) {
                        ui = ui.copy(composer = ui.composer.accept(request), sending = false,
                            changedDraft = false, timeline = ui.timeline.afterSend())
                    }
                    return@launch
                }
                withContext(io) {
                    owner.stageText(peer.accountId, request.text, request.replyTo, id, request.expiresAtMs)
                }
                if (owner !== session || selection != screen) return@launch
                val pending = PendingSend(id, request.text, request.replyTo, false, request.expiresAtMs)
                ui = ui.copy(composer = ui.composer.accept(request), changedDraft = false, pendingSend = pending)
                finishSend(owner, peer, selection, pending, discard = false)
            } catch (error: Exception) {
                if (owner === session && selection == screen) {
                    ui = ui.copy(sending = false, changedDraft = dirty && !persisted)
                    report(owner, error, R.string.error_retry_send)
                }
            } finally {
                if (owner === session) refreshes.trySend(owner)
            }
        }
    }

    fun resolveSend(action: PendingSend, discard: Boolean) {
        val owner = session ?: return
        val peer = ui.peer ?: return
        if (ui.sending || ui.pendingSend !== action || (!discard && (action.needsReview || action.expired()))) return
        val selection = screen
        ui = ui.copy(sending = true, problem = null)
        viewModelScope.launch {
            finishSend(owner, peer, selection, action, discard)
            if (owner === session) refreshes.trySend(owner)
        }
    }

    private suspend fun finishSend(
        owner: MobileSession, peer: Person, selection: Long, pending: PendingSend, discard: Boolean,
    ) {
        try {
            withContext(io) {
                if (discard) owner.discardSend(peer.accountId, pending.requestId)
                else owner.sendText(peer.accountId, pending.text, pending.replyTo,
                    pending.requestId, pending.expiresAtMs)
            }
            if (owner === session && selection == screen) {
                // An independent draft may already contain the next message.
                ui = ui.copy(sending = false, pendingSend = null,
                    timeline = if (discard) ui.timeline else ui.timeline.afterSend())
            }
        } catch (error: Exception) {
            if (owner === session && selection == screen) {
                ui = ui.copy(sending = false)
                report(owner, error, R.string.error_pending_send)
            }
        }
    }

    fun dismissProblem() { ui = ui.copy(problem = null) }

    fun lock() = finishSession(null, null)

    private fun finishSession(alias: String?, reason: Int?, rekeyed: Boolean = false) {
        reveals.current?.let(reveals::close)
        away.clear()
        live.clear()
        resumeNearby = false
        shares.close()
        calls.reset()
        archives.close(keepPicker = true)
        if (ui.entry == null && session == null) return
        val ticket = ++generation
        ++screen
        ++networkRevision
        alerts.reset()
        val current = ui
        val groupDraft = groups.reset()
        transfers.close()
        favorites.close()
        drive.close()
        files.close()
        profile.close()
        security.close()
        switching.reset()
        linking.reset()
        val owner = session
        session = null
        history.reschedule()
        save?.cancel()
        wifi?.close()
        wifi = null
        ui = PhoneState(lockGeneration = ticket)
        viewModelScope.launch(NonCancellable) {
            val success = withContext(io) {
                if (owner == null) return@withContext true
                val saved = try {
                    groupDraft?.persist(owner)
                    if (current.saveOnExit) current.peer?.let {
                        current.composer.persist(owner, it.accountId)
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
                rekeyed = rekeyed,
                problem = if (success) reason else R.string.error_finish,
            )
        }
    }

    private fun retire(owner: MobileSession): Boolean {
        return try { owner.lock(); true } catch (_: Exception) { false } finally { owner.close() }
    }

    override fun onCleared() {
        reveals.foreground(false)
        calls.reset()
        archives.close()
        shares.close()
        drive.close(forgetPicker = true)
        files.clear()
        profile.clear()
        security.clear()
        if (session != null || linking.joinView != null) lock()
        refreshes.close()
        super.onCleared()
    }
}
