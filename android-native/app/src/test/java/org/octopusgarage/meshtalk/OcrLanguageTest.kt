package org.octopusgarage.meshtalk

import java.util.Locale
import org.junit.Assert.*
import org.junit.Test

class OcrLanguageTest {
    @Test fun selectsOnlyBundledLanguagesAndOneEnglishFallback() {
        fun models(tag: String) = OcrLanguage.default(Locale.forLanguageTag(tag)).models
        assertEquals("chi_sim+eng", models("zh-CN"))
        for (tag in listOf("yue", "zh-HK", "zh-TW", "zh-Hant", "zh-MO")) {
            assertEquals("chi_tra+eng", models(tag))
        }
        assertEquals("jpn+eng", models("ja"))
        assertEquals("kor+eng", models("ko"))
        assertEquals("por+eng", models("pt-BR"))
        assertEquals("spa+eng", models("es"))
        assertEquals("eng", models("fr-CA"))
        assertEquals("eng", models("en-US"))
    }

    @Test fun unreadableOrOversizedResultsNeverAppearAsCompleteRecognition() {
        assertNull(recognizedText(null))
        assertNull(recognizedText(" \n  "))
        assertNull(recognizedText("a".repeat(16385)))
        assertEquals("Line A\n第二行", recognizedText("\n Line A\n第二行 \n"))
    }
}
