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
        val next: SearchPosition?
        val targets = when (val start = cursor) {
            is SearchPosition.Accounts -> {
                val page = accounts(start.first)
                next = page.next?.let { SearchPosition.Accounts(it) } ?: if (contacts) null else SearchPosition.Groups()
                page.people.map { SearchTarget.Account(it) }
            }
            is SearchPosition.Groups -> {
                if (contacts) return SearchCut(null)
                val page = groups(start.after)
                next = page.next?.let { SearchPosition.Groups(it) }
                page.items.filter { it.role.readable && it.temporary == null }
                    .map { SearchTarget.Group(it.id, it.name) }
            }
        }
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
            if (++hits == 48) {
                if (index == targets.lastIndex) return SearchCut(next)
                return SearchCut(when (target) {
                    is SearchTarget.Account -> SearchPosition.Accounts(targets[index + 1].id)
                    is SearchTarget.Group -> SearchPosition.Groups(target.id)
                })
            }
        }
        cursor = next ?: return SearchCut(null)
    }
    return SearchCut(cursor)
}
