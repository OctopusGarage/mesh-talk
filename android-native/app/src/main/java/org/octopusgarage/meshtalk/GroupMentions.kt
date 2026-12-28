package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.SuggestionChip
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.GroupMember

// Match the desktop composer's plain-text trigger. The recipient's signed
// display name at arrival determines attention, independently of this UI.
private val mentionTail = Regex("""(?:^|[^\p{L}\p{N}_@])@([^@\r\n]*)\z""")

private fun TextFieldValue.mentionPrefix(): String? {
    if (!selection.collapsed || '@' !in text || chatCode(text) != null) return null
    val before = text.substring(0, selection.start)
    val query = mentionTail.find(before)?.groupValues?.get(1) ?: return null
    val token = before.takeLastWhile { !it.isWhitespace() }
    if (token.contains("https://", ignoreCase = true) || token.contains("http://", ignoreCase = true)) return null
    return query
}

internal fun TextFieldValue.mentionQuery() = if (composition == null) mentionPrefix() else null

internal fun mentionNames(members: List<GroupMember>, query: String): List<String> =
    members.asSequence().filterNot { it.selfAccount }.mapNotNull { it.name }
        .filter { name ->
            name.isNotBlank() && name.none { it.isISOControl() } && name.startsWith(query, ignoreCase = true)
        }.distinct().toList()

internal fun TextFieldValue.mention(name: String): TextFieldValue? {
    val query = mentionQuery() ?: return null
    if (!name.startsWith(query, ignoreCase = true)) return null
    val start = selection.start - query.length
    val body = text.replaceRange(start, selection.start, "$name ")
    if (body.encodeToByteArray().size > Composer.MAX_BYTES) return null
    return TextFieldValue(body, TextRange(start + name.length + 1))
}

@Composable
internal fun GroupMentionBar(
    input: TextFieldValue, members: suspend () -> List<GroupMember>?, insert: (String) -> Unit,
) {
    val query = remember(input.text, input.selection) { input.mentionPrefix() } ?: return
    // One bounded roster per trigger. Never read the session on every keystroke.
    val start = input.selection.start - query.length
    var chosen by remember(start) { mutableStateOf(false) }
    if (chosen) return
    var roster by remember(start) { mutableStateOf<List<GroupMember>?>(null) }
    LaunchedEffect(start) { roster = members() }
    // A composing IME can repeatedly start and commit syllables within this
    // same trigger. Do not replace it or repeatedly fetch the roster.
    if (input.composition != null) return
    val choices = remember(roster, query) { mentionNames(roster.orEmpty(), query) }
    if (choices.isEmpty()) return
    val available = Composer.MAX_BYTES - input.text.encodeToByteArray().size + query.encodeToByteArray().size
    key(query) {
        LazyRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            items(choices, key = { it }) { name ->
                SuggestionChip(
                    onClick = { chosen = true; insert(name) }, enabled = name.encodeToByteArray().size + 1 <= available,
                    label = { Text("@$name", maxLines = 1, overflow = TextOverflow.Ellipsis) },
                    modifier = Modifier.widthIn(max = 240.dp).heightIn(min = 48.dp),
                )
            }
        }
    }
}
