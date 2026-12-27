package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.MessageMatches

internal data class MatchCursor(val ids: List<String>, val index: Int = 0) {
    val current get() = ids.getOrNull(index)
    fun move(delta: Int) = (index + delta).takeIf { it in ids.indices }?.let { copy(index = it) }
}

// The caller keys this subtree by session and peer. Keep queries out of
// saved state and drafts. Only a submission asks Rust to read history.
@Composable
internal fun ConversationSearch(
    blocked: Boolean,
    find: suspend (String) -> MessageMatches?,
    jump: (String) -> Unit,
    initial: ChatMatch? = null,
    consume: () -> Unit = {},
    close: () -> Unit,
) {
    BackHandler(onBack = close)
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    var query by remember { mutableStateOf(initial?.query.orEmpty()) }
    var busy by remember { mutableStateOf(false) }
    var result by remember { mutableStateOf(initial?.matches) }
    var cursor by remember { mutableStateOf(MatchCursor(initial?.matches?.ids.orEmpty())) }
    LaunchedEffect(Unit) { if (initial != null) consume() }
    val allowed = query.isNotBlank() && !blocked && !busy
    fun select(next: MatchCursor?) {
        if (next == null) return
        cursor = next
        next.current?.let(jump)
    }
    fun submit() {
        if (!allowed || busy) return
        focus.clearFocus()
        busy = true
        scope.launch {
            try {
                val found = find(query)
                result = found
                select(MatchCursor(found?.ids.orEmpty()))
            } finally {
                busy = false
            }
        }
    }
    Column(Modifier.fillMaxWidth().padding(vertical = 6.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = close) { Icon(Icons.Default.Close, stringResource(R.string.close)) }
            OutlinedTextField(
                value = query, onValueChange = {
                    if (it.length <= 4096 && it.toByteArray().size <= 4096) {
                        query = it
                        result = null
                        cursor = MatchCursor(emptyList())
                    }
                },
                label = { Text(stringResource(R.string.search_chat)) },
                modifier = Modifier.weight(1f), singleLine = true, enabled = !busy,
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { submit() }),
            )
            IconButton(onClick = ::submit, enabled = allowed) {
                Icon(Icons.Default.Search, stringResource(R.string.search_chat))
            }
        }
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        result?.let { matches ->
            Row(Modifier.fillMaxWidth().padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                val previous = cursor.move(-1)
                val next = cursor.move(1)
                val count = if (matches.ids.isEmpty()) stringResource(R.string.search_empty) else
                    stringResource(R.string.search_count, cursor.index + 1, matches.ids.size,
                        if (matches.truncated) "+" else "")
                Column(Modifier.weight(1f)) {
                    Text(count, style = MaterialTheme.typography.labelLarge)
                    Text(stringResource(R.string.search_recent, matches.coverage.toInt()),
                        color = LocalMeshColors.current.muted_foreground, style = MaterialTheme.typography.bodySmall)
                }
                IconButton(onClick = { select(previous) }, enabled = !blocked && !busy && previous != null) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.previous_match))
                }
                IconButton(onClick = { select(next) }, enabled = !blocked && !busy && next != null) {
                    Icon(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.next_match))
                }
            }
        }
    }
}
