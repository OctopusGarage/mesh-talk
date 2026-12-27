package org.octopusgarage.meshtalk

import uniffi.mesh_talk_mobile.ForwardOutcome
import uniffi.mesh_talk_mobile.ForwardSelection
import uniffi.mesh_talk_mobile.Person

internal enum class ForwardList(val label: Int) {
    CHATS(R.string.chats), GROUPS(R.string.groups), NEARBY(R.string.nearby)
}

internal data class ForwardCursor(
    val list: ForwardList = ForwardList.CHATS,
    private val pages: List<String> = emptyList(),
) {
    val after get() = pages.lastOrNull()
    fun next(id: String) = copy(pages = pages + id)
    fun back() = copy(pages = pages.dropLast(1))
    fun select(list: ForwardList) = if (this.list == list) this else ForwardCursor(list)
}

internal data class ForwardRecipient(val id: String, val name: String, val self: Boolean = false)
internal data class ForwardPage(val items: List<ForwardRecipient>, val next: String?)

internal data class ForwardPlan(
    val source: String,
    val anchor: String?,
    val ids: Set<String>,
    val recipient: ForwardRecipient,
    val merged: Boolean = false,
    val request: ForwardSelection? = null,
) {
    fun chooseMerged(value: Boolean) =
        if (request != null || ids.size < 2) this else copy(merged = value)
    fun canSubmit(current: Set<String>) = canSaveSelection(ids, current)
    fun ready(operation: String) = if (request != null) this else copy(
        request = ForwardSelection(operation, source, anchor, ids.toList(), recipient.id, merged)
    )
    fun finished(result: ForwardOutcome?) = result != null &&
        result.accepted.toInt() == (if (merged) 1 else ids.size) && result.failed == 0u && result.pending == 0u
}

internal class ForwardController(private val access: MessageAccess) {
    suspend fun record(source: String, id: String, offset: Int) =
        access(false) { it.forwardedRecord(source, id, offset.toUInt()) }

    // Project the existing directories. A contact with only a draft is
    // absent from searchTargets. Browsing never acknowledges an inbox page.
    suspend fun candidates(cursor: ForwardCursor): ForwardPage? = access(false) { owner ->
        fun Person.recipient(own: String? = null) = ForwardRecipient(accountId, name, accountId == own)
        when (cursor.list) {
            ForwardList.CHATS -> {
                val me = owner.identity().accountId
                val page = owner.searchTargets(cursor.after)
                ForwardPage(page.people.map { it.recipient(me) }, page.next)
            }
            ForwardList.GROUPS -> {
                val page = owner.groups(cursor.after)
                ForwardPage(page.items.filter { it.role.active && it.temporary == null }
                    .map { ForwardRecipient(it.id, it.name) }, page.next)
            }
            ForwardList.NEARBY -> {
                val page = owner.groupCandidates(cursor.after)
                ForwardPage(page.people.map { it.recipient() }, page.next)
            }
        }
    }

    suspend fun prepare(plan: ForwardPlan): ForwardPlan? =
        if (plan.request != null) plan else access(false) { plan.ready(it.forwardOperationId(newRequestId())) }

    suspend fun submit(request: ForwardSelection, attachment: Boolean): ForwardOutcome? =
        access(true) { if (attachment) it.forwardAttachment(request) else it.forwardText(request) }
}
