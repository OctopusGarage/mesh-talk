package org.octopusgarage.meshtalk

import java.util.Locale

internal enum class OcrLanguage(val code: String, val label: String) {
    English("eng", "English"),
    SimplifiedChinese("chi_sim", "简体中文"),
    TraditionalChinese("chi_tra", "繁體中文"),
    Japanese("jpn", "日本語"),
    Korean("kor", "한국어"),
    Portuguese("por", "Português"),
    Spanish("spa", "Español");

    val models get() = if (this == English) code else "$code+eng"

    companion object {
        fun default(locale: Locale) = when (locale.language) {
            "zh" -> if (locale.script == "Hant" ||
                locale.script != "Hans" && locale.country in setOf("HK", "MO", "TW")) {
                TraditionalChinese
            } else SimplifiedChinese
            "yue" -> TraditionalChinese
            "ja" -> Japanese
            "ko" -> Korean
            "pt" -> Portuguese
            "es" -> Spanish
            else -> English
        }
    }
}

internal fun recognizedText(value: String?): String? =
    value?.trim()?.takeIf { it.length in 1..16384 }
