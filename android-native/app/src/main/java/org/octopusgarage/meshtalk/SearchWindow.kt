package org.octopusgarage.meshtalk

import uniffi.mesh_talk_mobile.GroupPage
import uniffi.mesh_talk_mobile.MessageMatches
import uniffi.mesh_talk_mobile.Person
import uniffi.mesh_talk_mobile.SearchTargets

// Directory positions are inclusive. Channel listings use an exclusive lower bound.
internal sealed interface SearchPosition {
    data class Accounts(val first: String? = null) : SearchPosition
    data class Groups(val after: String? = null) : SearchPosition
}

internal sealed interface SearchTarget {
    val id: String
    data class Account(val peer: Person) : SearchTarget {
        override val id get() = peer.accountId
    }
    data class Group(override val id: String, val name: String) : SearchTarget
}

internal data class ChatMatch(val id: String, val query: String, val matches: MessageMatches)
internal data class SearchCut(val next: SearchPosition?)
internal data class SearchHit(val target: SearchTarget, val chat: ChatMatch? = null)

internal data class SourcePage(val targets: List<SearchTarget>, val next: SearchPosition?) {
    fun after(index: Int): SearchPosition? {
        if (index == targets.lastIndex) return next
        return when (val target = targets[index]) {
            is SearchTarget.Account -> SearchPosition.Accounts(targets[index + 1].id)
            is SearchTarget.Group -> SearchPosition.Groups(target.id)
        }
    }
}

private suspend fun sourcePage(
    cursor: SearchPosition, contacts: Boolean, accounts: suspend (String?) -> SearchTargets?,
    groups: suspend (String?) -> GroupPage?,
): SourcePage? {
    return when (cursor) {
        is SearchPosition.Accounts -> {
            val page = accounts(cursor.first) ?: return null
            val next = page.next?.let { SearchPosition.Accounts(it) } ?: if (contacts) null else SearchPosition.Groups()
            SourcePage(page.people.map { SearchTarget.Account(it) }, next)
        }
        is SearchPosition.Groups -> if (contacts) {
            SourcePage(emptyList(), null)
        } else {
            val page = groups(cursor.after) ?: return null
            val targets = page.items.filter { it.role.readable && it.temporary == null }
                .map { SearchTarget.Group(it.id, it.name) }
            SourcePage(targets, page.next?.let { SearchPosition.Groups(it) })
        }
    }
}

// Four conversations at most, even for a large roster. A page of invitations
// must still advance the group cursor without opening a history.
internal suspend fun transferTargets(
    first: SearchPosition, accounts: suspend (String?) -> SearchTargets?, groups: suspend (String?) -> GroupPage?,
): SourcePage? {
    var cursor = first
    val selected = mutableListOf<SearchTarget>()
    repeat(2) {
        val page = sourcePage(cursor, false, accounts, groups) ?: return null
        for ((index, target) in page.targets.withIndex()) {
            selected.add(target)
            if (selected.size == 4) return SourcePage(selected, page.after(index))
        }
        cursor = page.next ?: return SourcePage(selected, null)
    }
    return SourcePage(selected, cursor)
}

// Keep at most one input page. Each read returns to the session owner before
// issuing another request, so a closed search never queues a roster of work.
internal suspend fun searchWindow(
    query: String, first: SearchPosition, contacts: Boolean, active: () -> Boolean,
    accounts: suspend (String?) -> SearchTargets,
    groups: suspend (String?) -> GroupPage,
    find: suspend (SearchTarget) -> MessageMatches?,
    progress: (SearchHit) -> Unit,
): SearchCut? {
    var cursor = first
    var hits = 0
    repeat(4) {
        if (!active()) return null
        val page = sourcePage(cursor, contacts, accounts, groups) ?: return null
        val targets = page.targets
        if (!active()) return null
        for ((index, target) in targets.withIndex()) {
            if (!active()) return null
            if (contacts) {
                if (target !is SearchTarget.Account || !target.peer.matchesContact(query)) continue
                progress(SearchHit(target))
            } else {
                val result = find(target)
                if (!active()) return null
                if (result == null || result.ids.isEmpty()) continue
                progress(SearchHit(target, ChatMatch(target.id, query, result)))
            }
            if (++hits == 48) return SearchCut(page.after(index))
        }
        cursor = page.next ?: return SearchCut(null)
    }
    return SearchCut(cursor)
}
