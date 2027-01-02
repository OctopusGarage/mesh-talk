package org.octopusgarage.meshtalk

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.*

class SearchWindowTest {
    private fun peer(id: String) = Person(id, id, id, null, false, true, false, 0u, null, null, false)
    private fun group(id: String, role: GroupRole = GroupRole.OWNER) =
        GroupInfo(id, "Trip", role, GroupRoute.LOCAL, 0u, false, 0u, null, null)
    private fun found(key: String) = MessageMatches(listOf("exact-$key"), 1u, false)

    @Test fun transferRosterResumesFromTheNextAccountOrAfterTheLastReadableGroup() = runBlocking {
        val chats = listOf("self", "a", "b", "c", "d")
        val rooms = listOf("i", "j", "k", "l", "m", "n")
        suspend fun slice(start: SearchPosition) = checkNotNull(transferTargets(start,
            { first ->
                // Self is injected once before the first sorted contact page.
                val visible = if (first == null) chats else chats.drop(1).filter { it >= first }
                SearchTargets(visible.map(::peer), null)
            },
            { after -> GroupPage(rooms.filter { after == null || it > after }.map {
                group(it, if (it == "j") GroupRole.INVITED else GroupRole.MEMBER)
            }, null) }))
        assertNull(transferTargets(SearchPosition.Accounts(), { null }, { error("stale") }))
        val first = slice(SearchPosition.Accounts())
        assertEquals(chats.take(4), first.targets.map { it.id })
        assertEquals(SearchPosition.Accounts("d"), first.next)
        val second = slice(checkNotNull(first.next))
        assertEquals(listOf("d", "i", "k", "l"), second.targets.map { it.id })
        assertEquals(SearchPosition.Groups("l"), second.next)
        val last = slice(checkNotNull(second.next))
        assertEquals(listOf("m", "n"), last.targets.map { it.id })
        assertNull(last.next)
    }

    @Test fun searchesReadablePermanentGroupsAfterTheAccountDirectory() = runBlocking {
        val results = mutableListOf<SearchHit>()
        val queried = mutableListOf<String>()
        val cut = searchWindow("needle", SearchPosition.Accounts(), false, { true },
            { SearchTargets(listOf(peer("self")), null) }, {
                assertNull(it)
                GroupPage(listOf(group("a", GroupRole.INVITED), group("b", GroupRole.UNKNOWN),
                    group("c").copy(temporary = TemporaryWindow(false, null, null, 2uL, 1uL)),
                    group("d"), group("e", GroupRole.LEFT)), null)
            }, { queried.add(it.id); found(it.id) }, results::add)
        assertEquals(listOf("self", "d", "e"), queried)
        assertEquals(queried, results.map { it.target.id })
        assertEquals("exact-d", results[1].chat?.matches?.ids?.single())
        assertEquals("needle", results[1].chat?.query)
        assertNull(checkNotNull(cut).next)
    }

    @Test fun resumesAfterTheLastGroupEvenWhenTheHitLimitCutsThroughItsPage() = runBlocking {
        val seen = mutableListOf<String>()
        val ids = List(60) { it.toString().padStart(2, '0') }
        suspend fun scan(first: SearchPosition) = searchWindow("trip", first, false, { true },
            { SearchTargets(List(20) { peer("user$it") }, null) }, { after ->
                val rest = ids.filter { after == null || it > after }
                val page = rest.take(32)
                GroupPage(page.map { group(it) }, page.lastOrNull()?.takeIf { rest.size > page.size })
            }, { found(it.id) }, { seen.add(it.target.id) })
        val next = checkNotNull(scan(SearchPosition.Accounts())?.next)
        assertEquals(48, seen.size)
        assertEquals(SearchPosition.Groups("27"), next)
        assertNull(checkNotNull(scan(next)).next)
        assertEquals(ids, seen.drop(20))
    }

    @Test fun contactModeDoesNotEnumerateGroupsOrReadMessages() = runBlocking {
        val hits = mutableListOf<SearchHit>()
        val cut = searchWindow("ALICE", SearchPosition.Accounts(), true, { true },
            { SearchTargets(listOf(peer("Alice"), peer("Bob")), null) },
            { error("group lookup") }, { error("message lookup") }, hits::add)
        assertNull(checkNotNull(cut).next)
        assertEquals("Alice", hits.single().target.id)
        assertNull(hits.single().chat)
    }

    @Test fun aClosedScreenCannotPublishTheInFlightGroupResult() = runBlocking {
        var active = true
        val cut = searchWindow("trip", SearchPosition.Groups(), false, { active },
            { error("wrong cursor") }, { GroupPage(listOf(group("a"), group("b")), null) },
            { active = false; found(it.id) }, { error("stale hit") })
        assertNull(cut)
    }
}
