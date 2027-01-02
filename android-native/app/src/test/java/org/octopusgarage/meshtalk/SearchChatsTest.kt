package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Person

class SearchChatsTest {
    @Test fun contactLookupUsesPublicAndPrivateNamesAndAnExactAccountSubstringOnly() {
        val peer = Person("a93bfbc01234", "旅途好友", "Ana Rivera", null, false, true, false,
            0u, null, "confidential draft", true)
        assertTrue(peer.matchesContact(" 旅途 "))
        assertTrue(peer.matchesContact("riverA"))
        assertTrue(peer.matchesContact("FBC012"))
        assertFalse(peer.matchesContact("confidential"))
        assertFalse(peer.matchesContact("  "))
        assertFalse(peer.matchesContact(".*"))
        assertFalse(peer.matchesContact("ana 旅途"))
    }
}
