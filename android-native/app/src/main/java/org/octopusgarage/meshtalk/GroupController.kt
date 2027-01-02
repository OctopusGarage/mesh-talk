package org.octopusgarage.meshtalk

import android.os.SystemClock
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.*

internal val GroupRole.active get() = this == GroupRole.MEMBER || this == GroupRole.OWNER
internal val GroupRole.readable get() = this != GroupRole.INVITED && this != GroupRole.UNKNOWN

// A selected offline group can need several checkpoint phases. Yield the
// session dispatcher between steps and leave long backlogs to explicit retry.
internal suspend fun advanceMembership(
    info: GroupInfo, current: () -> Boolean, step: suspend () -> Boolean,
): Boolean {
    if (info.role != GroupRole.UNKNOWN || info.route != GroupRoute.RECONCILING) return false
    var turns = 0
    while (turns < 8 && current() && step()) turns++
    return turns > 0 && current()
}

internal val OperationState.terminal get() = this == OperationState.COMMITTED ||
    this == OperationState.CANCELLED || this == OperationState.REJECTED

internal data class GroupEdit(val group: String, val composer: Composer) {
    fun persist(owner: MobileSession) {
        composer.persist(owner, group)
    }
}

internal data class GroupView(
    val cursors: List<String> = emptyList(),
    val page: GroupPage? = null,
    val sampledAt: Long = 0L,
    val id: String? = null,
    val info: GroupInfo? = null,
    val metadata: GroupMetadata? = null,
    val timeline: Timeline = Timeline(),
    val openingMatch: ChatMatch? = null,
    val followUp: String? = null,
    val editor: Composer? = null,
    val changed: Boolean = false,
    val pending: List<GroupStatus> = emptyList(),
    val last: GroupStatus? = null,
    val loading: Boolean = true,
    val saving: Boolean = false,
    val creating: Boolean = false,
    val error: Int? = null,
) {
    val unsaved get() = if (id != null && editor != null && changed && !saving && info?.temporary == null)
        GroupEdit(id, editor) else null

    val deadline: Long? get() {
        val remaining = info?.temporary?.remainingMs
            ?: page?.items?.mapNotNull { it.temporary?.remainingMs }?.minOrNull() ?: return null
        return sampledAt + remaining.toLong()
    }

    fun updated(
        info: GroupInfo, page: Timeline, initial: Composer?, work: List<GroupStatus>, status: GroupStatus?,
        shared: GroupMetadata? = null,
    ) = copy(info = info, timeline = page, loading = false, pending = work, last = status,
            metadata = shared?.takeIf {
                it.group == id && id == info.id && info.role.active && info.temporary == null
            },
            editor = when {
                info.role.active -> editor ?: initial
                info.role == GroupRole.UNKNOWN -> editor
                else -> null
            },
            changed = (info.role.active || info.role == GroupRole.UNKNOWN) && changed,
            error = if (page.missing) R.string.missing_message else error)
}

// All selection and draft state belongs to the same phone session. The only
// call outside the serial queue waits on an already owned creation task.
internal class GroupController(
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val canRead: () -> Boolean,
    private val wake: (MobileSession) -> Unit,
) {
    var view by mutableStateOf<GroupView?>(null)
        private set
    val photos = GroupPhotos(this)
    private var revision = 0L
    private var save: Job? = null
    private var creating: MobileGroupCreation? = null
    val reactions = ReactionReader(io, group = true) { id ->
        session()?.takeIf { view?.id == id && view?.info?.role?.active == true }
    }

    private fun select(next: GroupView?) {
        photos.dismiss()
        revision++
        save?.cancel()
        save = null
        view = next
        if (next != null) retry()
    }

    fun retry() { session()?.let(wake) }

    fun list(cursors: List<String> = emptyList()) = select(GroupView(cursors))
    fun open(id: String) = select(GroupView(view?.cursors.orEmpty(), id = id))

    fun openFollowUp(id: String, message: String) =
        select(GroupView(id = id, followUp = message))

    fun openMatch(id: String, match: ChatMatch) {
        if (match.id == id && match.matches.ids.isNotEmpty()) {
            select(GroupView(view?.cursors.orEmpty(), id = id, openingMatch = match))
        }
    }

    fun consumedMatch() { view = view?.copy(openingMatch = null) }

    fun expire(deadline: Long) {
        val here = view ?: return
        if (here.deadline != deadline) return
        if (here.id != null) list(here.cursors)
        else {
            // Keep any in-flight creation and its cancellation handle.
            view = here.copy(page = null)
            retry()
        }
    }

    fun reset(): GroupEdit? {
        photos.lock()
        val draft = view?.unsaved
        val task = creating
        creating = null
        if (task != null) scope.launch(io + NonCancellable) { task.cancel() }
        select(null)
        return draft
    }

    fun back() {
        val here = view ?: return
        if (here.creating) {
            cancelCreation()
            return
        }
        if (here.saving) return
        if (here.id == null) return select(null)
        val draft = here.unsaved
        if (draft == null) return list(here.cursors)
        val owner = session() ?: return
        save?.cancel()
        val version = ++revision
        view = here.copy(saving = true)
        scope.launch {
            try {
                withContext(io) { draft.persist(owner) }
                if (valid(owner, version)) list(here.cursors)
            } catch (error: Exception) { failure(error, owner, version, R.string.error_draft) }
        }
    }

    private fun valid(owner: MobileSession, version: Long) = session() === owner && revision == version

    private fun failure(error: Exception, owner: MobileSession, version: Long, problem: Int) {
        if (error is CancellationException) throw error
        if (valid(owner, version)) view = view?.copy(saving = false, creating = false, loading = false, error = problem)
    }

    suspend fun refresh(owner: MobileSession) {
        val here = view ?: return
        if (here.saving || here.creating || session() !== owner) return
        val version = revision
        try {
            val id = here.id
            if (id == null) {
                val start = SystemClock.elapsedRealtime()
                val groups = withContext(io) { owner.groups(here.cursors.lastOrNull()) }
                val sampled = if (groups.items.any { it.temporary != null }) start else 0L
                if (valid(owner, version)) view = here.copy(page = groups, sampledAt = sampled, loading = false, error = null)
                return
            }
            val start = SystemClock.elapsedRealtime()
            val initial = withContext(io) { owner.groupInfo(id) }
            val advanced = advanceMembership(initial, { valid(owner, version) }) {
                withContext(io) { owner.advanceOfflineGroup(id) }
            }
            if (!valid(owner, version)) return
            val next = withContext(io) {
                val info = if (advanced) owner.groupInfo(id) else initial
                val timeline = if (info.role.readable) {
                    val target = (here.followUp ?: here.openingMatch?.matches?.ids?.firstOrNull())
                        ?.takeIf { here.timeline.window == null && info.temporary == null }
                    here.timeline.load(target ?: here.timeline.anchor, target != null) { owner.groupHistory(id, it) }
                } else Timeline()
                val draft = if (info.role.active && here.editor == null) {
                    Composer.open(owner.groupDraft(id), null)
                } else null
                val pending = owner.groupPending(id)
                val latest = here.last?.let { known ->
                    // A full page may omit a still-pending operation. Never
                    // issue an active status query on every such refresh.
                    pending.find { it.id == known.id }
                        ?: if (known.state.terminal || pending.size >= 32) known else owner.groupOperation(id, known.id)
                }
                // Only the open, non-temporary group requests shared content.
                // An unavailable projection must not replace or block chat.
                val metadata = if (info.role.active && info.temporary == null) {
                    try { owner.groupMetadata(id) } catch (_: MobileException) { null }
                } else null
                here.updated(info, timeline, draft, pending, latest, metadata)
                    .copy(sampledAt = if (info.temporary == null) 0L else start)
            }
            if (valid(owner, version)) {
                // A refresh must never replace an edit made during the read.
                val live = view ?: return
                val match = live.openingMatch?.takeIf { next.info?.role?.readable == true && next.info.temporary == null }
                val shown = next.copy(openingMatch = match, followUp = null)
                view = if ((next.info?.role?.active == true || next.info?.role == GroupRole.UNKNOWN) && live.editor != null)
                    shown.copy(editor = live.editor, changed = live.changed) else shown
            }
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            if (!valid(owner, version)) return
            if (error is MobileException.ChatEnded) {
                list(here.cursors)
                return
            }
            view = view?.copy(
                info = null, metadata = null, timeline = Timeline(), loading = false, error = R.string.group_failed,
                editor = if (here.info?.temporary != null) null else view?.editor,
            )
        }
    }

    suspend fun findMessages(query: String): MessageMatches? {
        val id = view?.id ?: return null
        if (view?.info?.role?.readable != true) return null
        val version = revision
        return read { it.findGroupMessages(id, query) }.also {
            if (it == null && revision == version) view = view?.copy(error = R.string.error_search_chat)
        }
    }

    suspend fun markVisible(group: String, ids: List<String>) {
        if (!canRead()) return
        val here = view ?: return
        if (here.id != group || here.loading || here.saving || here.info?.role?.readable != true) return
        val observed = here.timeline.messages.filter { it.unread && !it.mine && !it.unavailable && it.id in ids }.map { it.id }
        if (observed.isEmpty()) return
        val version = revision
        val marked = read { it.markGroupVisible(group, observed) }
        if (version != revision) return
        if (marked == null) view = view?.copy(error = R.string.error_mark_read)
        else retry()
    }

    fun invalidateHistory(target: String) {
        val here = view?.takeIf { it.id == target } ?: return
        // Invalidate a refresh that read the old page. Keep the editor and
        // its draft save intact. The write queues a fresh group projection.
        revision++
        view = here.copy(timeline = Timeline())
    }

    fun page(target: String?) {
        val owner = session() ?: return
        val here = view ?: return
        val id = here.id ?: return
        if (here.saving || here.loading) return
        val version = ++revision
        view = here.copy(loading = true, error = null)
        scope.launch {
            try {
                val timeline = withContext(io) {
                    here.timeline.load(target, true) { owner.groupHistory(id, it) }
                }
                if (valid(owner, version)) view = view?.copy(
                    loading = false, timeline = timeline, error = if (timeline.missing) R.string.missing_message else null,
                )
            } catch (error: Exception) { failure(error, owner, version, R.string.group_failed) }
        }
    }

    fun edit(composer: Composer) {
        val owner = session() ?: return
        val here = view ?: return
        val id = here.id ?: return
        if (here.saving || here.info?.role?.active != true || here.editor == null || composer == here.editor ||
            composer.text.toByteArray().size > Composer.MAX_BYTES) return
        val temporary = here.info.temporary != null
        view = here.copy(editor = composer, changed = !temporary, error = null)
        save?.cancel()
        if (temporary) return
        save = scope.launch {
            delay(300)
            try {
                withContext(io) { GroupEdit(id, composer).persist(owner) }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() === owner && view?.id == id && view?.editor == composer) {
                    view = view?.copy(error = R.string.error_draft)
                }
            }
        }
    }

    fun reloadDraft() {
        val here = view ?: return
        val id = here.id ?: return
        if (!here.saving) open(id)
    }

    fun toggleMute() {
        val owner = session() ?: return
        val here = view ?: return
        val id = here.id ?: return
        val info = here.info ?: return
        if (here.saving || here.loading || !info.role.active || info.temporary != null) return
        val version = ++revision
        // This local preference never submits, flushes or replaces the editor.
        view = here.copy(loading = true, error = null)
        scope.launch {
            try {
                withContext(io) { owner.setGroupMuted(id, !info.muted) }
                if (session() === owner) wake(owner)
            } catch (error: Exception) {
                failure(error, owner, version, R.string.group_failed)
            }
        }
    }

    fun send(durationMs: ULong?) = submit(durationMs = durationMs)
    fun act(action: GroupAction, value: String? = null) = submit(action == GroupAction.DECLINE) { owner, id, operation ->
        owner.groupAction(id, operation, action, value)
    }

    fun react(message: String, emoji: String, remove: Boolean) = submit { owner, id, operation ->
        owner.groupReact(id, operation, message, emoji, remove)
    }

    fun recall(message: String) = submit { owner, id, operation ->
        owner.groupRecall(id, operation, message)
    }

    suspend fun favorite(group: String, anchor: String?, messages: Set<String>): Boolean {
        if (view?.id != group) return false
        val saved = read { it.favoriteGroupMessages(group, anchor, messages.toList()) } != null
        if (saved) retry()
        return saved
    }

    private fun submit(
        decline: Boolean = false,
        durationMs: ULong? = null,
        action: ((MobileSession, String, String) -> GroupStatus)? = null,
    ) {
        val owner = session() ?: return
        val here = view ?: return
        val id = here.id ?: return
        val draft = here.editor
        if (here.saving || here.loading || here.info == null ||
            action == null && (!here.info.role.active || draft?.valid != true)) return
        val deadline = if (action == null) draft?.deadline(durationMs) else null
        val version = ++revision
        save?.cancel()
        view = here.copy(saving = true, error = null)
        scope.launch {
            var request: String? = null
            try {
                val status = withContext(io) {
                    here.unsaved?.persist(owner)
                    val operation = (if (action == null) draft?.requestId else null) ?: owner.groupOperationId()
                    request = operation
                    if (action != null) action(owner, id, operation)
                    else owner.groupComposed(id, operation, checkNotNull(draft).text, draft.replyTo,
                        deadline, draft.protection)
                }
                if (!valid(owner, version)) return@launch
                if (decline && status.state != OperationState.REJECTED) {
                    list(here.cursors)
                    return@launch
                }
                val sent = action == null && status.state != OperationState.REJECTED && status.state != OperationState.CANCELLED
                view = here.copy(saving = false, changed = false, last = status, error = null,
                    editor = if (sent) Composer() else draft,
                    timeline = if (sent) Timeline(scrollRequest = here.timeline.scrollRequest + 1) else here.timeline)
                retry()
            } catch (error: Exception) {
                failure(error, owner, version, R.string.group_failed)
                if (action == null && valid(owner, version) && request != null) {
                    view = view?.copy(editor = draft?.copy(requestId = request, expiresAtMs = deadline), changed = false)
                }
            }
        }
    }

    suspend fun publish(update: GroupUpdate): Boolean {
        val owner = session() ?: return false
        val here = view ?: return false
        if (here.id != update.group || here.saving || !update.current(here.metadata)) return false
        return try {
            read { it.publishGroupUpdate(update) } != null
        } finally {
            if (session() === owner) wake(owner)
        }
    }

    suspend fun candidates(first: String?): Inbox? = read { it.groupCandidates(first) }
    suspend fun members(id: String): List<GroupMember>? = read { it.groupMembers(id) }

    private suspend fun <T> read(query: (MobileSession) -> T): T? {
        val owner = session() ?: return null
        val version = revision
        return try {
            withContext(io) { query(owner) }.takeIf { valid(owner, version) }
        } catch (cancel: CancellationException) { throw cancel } catch (_: Exception) { null }
    }

    fun cancelCreation() {
        val task = creating
        if (view?.creating != true) return
        revision++
        creating = null
        view = view?.copy(creating = false)
        if (task != null) scope.launch(io + NonCancellable) { task.cancel() }
        retry()
    }

    fun create(name: String, accounts: List<String>, rule: TemporaryRule? = null) {
        val owner = session() ?: return
        val here = view ?: return
        if (here.creating || here.id != null || accounts.isEmpty() || name.isBlank()) return
        val version = ++revision
        view = here.copy(creating = true, error = null)
        scope.launch(NonCancellable) {
            var handle: MobileGroupCreation? = null
            try {
                val task = withContext(io) {
                    if (rule == null) owner.beginGroup(name, accounts)
                    else owner.beginTemporaryGroup(name, accounts, rule)
                }
                handle = task
                if (!valid(owner, version)) return@launch
                creating = task
                val id = withContext(Dispatchers.IO) { task.finish() }
                if (valid(owner, version)) open(id)
            } catch (error: Exception) {
                failure(error, owner, version, R.string.group_create_failed)
            } finally {
                if (creating === handle) creating = null
                withContext(io) { handle?.close() }
            }
        }
    }
}
