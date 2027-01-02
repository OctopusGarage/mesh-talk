package org.octopusgarage.meshtalk

import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import java.util.Locale

class TranslationSourceTest {
    @Test fun previousRequestCannotPostOrDisplayAfterOwnerOrTextChanges() = runBlocking {
        var live = true
        var reads = 0
        val input = TranslationSource("draft", current = { live }, read = { reads++; "draft" })
        assertTrue(input.confirm())
        live = false
        assertFalse(input.confirm())
        assertEquals(1, reads)
        live = true
        assertFalse(TranslationSource("draft", { live }, { live = false; "draft" }).confirm())
        assertFalse(TranslationSource("draft", { true }, { "changed" }).confirm())
        assertFalse(TranslationSource("draft", { true }, { null }).confirm())
    }

    @Test fun limitsApplyToWholeMessagesBeforeAnyNetworkOrModelWork() = runBlocking {
        for (bad in listOf(" ", "ok\u0000", "a".repeat(4001), "\uD800")) {
            assertFalse(TranslationSource(bad, { true }, { error("must not resolve") }).confirm())
        }
        val text = "🧭".repeat(4000)
        assertTrue(TranslationSource(text, { true }, { text }).confirm())
        assertNull(validTranslation("", text))
        assertNull(validTranslation("a".repeat(64001), text))
        assertNull(validTranslation("hidden\u0000", text))
        assertEquals(text, validTranslation(text, text))
    }

    @Test fun preferTheExactLocalScriptAndUseOnlyInstalledPairs() {
        val available = listOf(LanguagePair("en", "zh-CN"), LanguagePair("en", "zh-TW"),
            LanguagePair("zh-CN", "en"))
        assertEquals("zh-TW", defaultPair(available, Locale.forLanguageTag("zh-Hant-HK"))?.target)
        assertEquals("zh-CN", defaultPair(available, Locale.SIMPLIFIED_CHINESE)?.target)
        assertEquals("en", defaultPair(available, Locale.UK)?.target)
        assertEquals(available.first(), defaultPair(available, Locale.GERMANY))
        assertNull(defaultPair(emptyList(), Locale.GERMANY))
    }
}
