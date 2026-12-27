package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.MessageMatches
import uniffi.mesh_talk_mobile.Person

internal data class ChatMatch(val peer: Person, val query: String, val matches: MessageMatches)
internal data class SearchCut(val next: String?)

@Composable
internal fun SearchChats(phone: PhoneModel, own: String, back: () -> Unit) {
    BackHandler(onBack = back)
    val focus = LocalFocusManager.current
    val colors = LocalMeshColors.current
    var input by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    var pages by remember { mutableStateOf(listOf<String?>(null)) }
    var turn by remember { mutableLongStateOf(0L) }
    var busy by remember { mutableStateOf(false) }
    var cut by remember { mutableStateOf<SearchCut?>(null) }
    val results = remember(turn) { mutableStateListOf<ChatMatch>() }

    fun submit() {
        if (input.isBlank()) return
        focus.clearFocus()
        query = input
        pages = listOf(null)
        cut = null
        turn++
    }
    LaunchedEffect(turn) {
        if (query.isBlank()) return@LaunchedEffect
        busy = true
        cut = null
        cut = phone.searchChats(query, pages.last()) { results.add(it) }
        busy = false
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back_chats)) }
            OutlinedTextField(value = input, onValueChange = {
                if (it.length <= 4096 && it.toByteArray().size <= 4096) input = it
            }, modifier = Modifier.weight(1f), singleLine = true,
                label = { Text(stringResource(R.string.search_chats)) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { submit() }))
            IconButton(enabled = input.isNotBlank(), onClick = ::submit) {
                Icon(Icons.Default.Search, stringResource(R.string.search_chats))
            }
        }
        Text(stringResource(R.string.search_chats_hint), color = colors.muted_foreground,
            style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 16.dp))
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (!busy && cut != null && results.isEmpty()) {
            Text(stringResource(R.string.search_empty), Modifier.padding(16.dp))
        }
        key(turn) {
            LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                items(results, key = { it.peer.accountId }) { hit ->
                    val peer = hit.peer
                    val self = peer.accountId == own
                    val title = if (self) stringResource(R.string.message_self) else peer.name
                    Row(Modifier.fillMaxWidth().clickable { phone.open(peer, hit) }.padding(16.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        Avatar(title, peer.nearby, self)
                        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            Text(peer.accountId.take(10), style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
                        }
                        Text(hit.matches.ids.size.toString() + if (hit.matches.truncated) "+" else "", color = colors.primary)
                        Icon(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.jump_to_message))
                    }
                    HorizontalDivider()
                }
            }
        }
        val next = cut?.next
        if (!busy && (pages.size > 1 || next != null)) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(enabled = pages.size > 1, onClick = { pages = pages.dropLast(1); turn++ }) {
                    Text(stringResource(R.string.previous_page))
                }
                TextButton(enabled = next != null, onClick = { pages = pages + next; turn++ }) {
                    Text(stringResource(R.string.next_page))
                }
            }
        }
    }
}
