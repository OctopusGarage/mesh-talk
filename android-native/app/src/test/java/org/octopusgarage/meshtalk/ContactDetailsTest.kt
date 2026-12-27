package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class ContactDetailsTest {
    @Test fun aliasUsesThePortableUnicodeLimitAndCanBeCleared() {
        assertTrue(validAlias(""))
        assertTrue(validAlias("🌲".repeat(256)))
        assertFalse(validAlias("🌲".repeat(257)))
        assertFalse(validAlias("a".repeat(257)))
        assertFalse(validAlias("Name\nAnother"))
    }
}
