package org.octopusgarage.meshtalk

import java.util.Locale

// Never save this object or the reply. Re-read the exact row or draft on
// confirmation and again after delivery before displaying or applying text.
internal class TranslationSource(
    val text: String, val current: () -> Boolean, private val read: suspend () -> String?,
    val replace: ((String) -> Unit)? = null,
) {
    suspend fun confirm() = text.isNotBlank() && '\u0000' !in text && text.length <= 8000 &&
        text.codePointCount(0, text.length) <= 4000 && text.toByteArray().decodeToString() == text &&
        current() && read() == text && current()
}

internal fun validTranslation(value: String?, original: String): String? {
    if (value == null || value.isBlank() || '\u0000' in value || value.toByteArray().size > 64_000) return null
    return if (value.trim() == original.trim()) original else value
}

internal data class LanguagePair(val source: String, val target: String)

internal fun defaultPair(pairs: List<LanguagePair>, locale: Locale): LanguagePair? {
    val tag = when {
        locale.language != "zh" -> locale.toLanguageTag()
        locale.script == "Hant" || locale.country in setOf("HK", "TW", "MO") -> "zh-TW"
        else -> "zh-CN"
    }
    return pairs.firstOrNull { it.target == locale.toLanguageTag() }
        ?: pairs.firstOrNull { it.target == tag }
        ?: pairs.firstOrNull { Locale.forLanguageTag(it.target).language == locale.language }
        ?: pairs.firstOrNull()
}
