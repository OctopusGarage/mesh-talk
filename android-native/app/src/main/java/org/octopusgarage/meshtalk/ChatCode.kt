package org.octopusgarage.meshtalk

// The desktop text contract lives in frontend/src/lib/codeBlock.ts. Only an
// entire fenced message is a code card. The draft and the wire stay plain text.
internal data class ChatCode(val body: String, val language: String) {
    fun fenced(): String {
        var longest = 2
        var run = 0
        for (ch in body) {
            run = if (ch == '`') run + 1 else 0
            longest = maxOf(run, longest)
        }
        val fence = "`".repeat(longest + 1)
        return "$fence$language\n$body\n$fence"
    }
}

private val languageTag = Regex("[a-zA-Z0-9_+-]{0,32}")

internal fun chatCode(text: String): ChatCode? {
    if (!text.startsWith("```")) return null
    val newline = text.indexOf('\n')
    if (newline < 0) return null
    val fence = text.takeWhile { it == '`' }
    val language = text.substring(fence.length, newline)
    if (!languageTag.matches(language) || !text.endsWith("\n$fence")) return null
    val body = text.substring(newline + 1, maxOf(newline + 1, text.length - fence.length - 1))
    if (body.splitToSequence('\n').any { it == fence }) return null
    return ChatCode(body, language)
}

internal fun Composer.toggleCode(): Composer? {
    if (!valid) return null
    val body = chatCode(text)?.body ?: ChatCode(text, "").fenced()
    return edit(body).takeIf { it.valid }
}

internal fun clipboardText(messages: List<String>): String? =
    messages.joinToString("\n") { chatCode(it)?.body ?: it }.takeIf { it.isNotEmpty() }
