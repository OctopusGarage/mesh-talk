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
import uniffi.mesh_talk_mobile.Person

internal fun Person.matchesContact(input: String): Boolean {
    val term = input.trim()
    return term.isNotEmpty() && (name.contains(term, true) ||
        originalName.contains(term, true) || accountId.contains(term, true))
}

@Composable
internal fun SearchChats(phone: PhoneModel, own: String, back: () -> Unit) {
    BackHandler(onBack = back)
    val focus = LocalFocusManager.current
    val colors = LocalMeshColors.current
    var input by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    var pages by remember { mutableStateOf(listOf<SearchPosition>(SearchPosition.Accounts())) }
    var turn by remember { mutableLongStateOf(0L) }
    var busy by remember { mutableStateOf(false) }
    var cut by remember { mutableStateOf<SearchCut?>(null) }
    var contacts by remember { mutableStateOf(false) }
    val titleId = if (contacts) R.string.search_contacts else R.string.search_chats
    val results = remember(turn) { mutableStateListOf<SearchHit>() }

    fun start(value: String) {
        query = value
        pages = listOf(SearchPosition.Accounts())
        cut = null
        busy = false
        turn++
    }
    fun submit() {
        if (input.isBlank()) return
        focus.clearFocus()
        start(input)
    }
    LaunchedEffect(turn) {
        if (query.isBlank()) return@LaunchedEffect
        busy = true
        cut = null
        cut = phone.searchChats(query, pages.last(), contacts) { results.add(it) }
        busy = false
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back_chats)) }
            OutlinedTextField(value = input, onValueChange = {
                if (it.length <= 4096 && it.toByteArray().size <= 4096) {
                    input = it
                    if (query.isNotEmpty() && query != it) start("")
                }
            }, modifier = Modifier.weight(1f), singleLine = true,
                label = { Text(stringResource(titleId)) },
                keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                keyboardActions = KeyboardActions(onSearch = { submit() }))
            IconButton(enabled = input.isNotBlank(), onClick = ::submit) {
                Icon(Icons.Default.Search, stringResource(titleId))
            }
        }
        Box(Modifier.padding(horizontal = 16.dp)) {
            ChoiceRow(stringResource(R.string.search_contacts), contacts, true) {
                contacts = it
                if (input.isNotBlank()) submit()
                else start("")
            }
        }
        Text(stringResource(if (contacts) R.string.search_contacts_hint else R.string.search_chats_hint), color = colors.muted_foreground,
            style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 16.dp))
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (!busy && cut != null && results.isEmpty()) {
            Text(stringResource(R.string.search_empty), Modifier.padding(16.dp))
        }
        key(turn) {
            LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                items(results, key = { it.target.id }) { hit ->
                    val target = hit.target
                    val peer = (target as? SearchTarget.Account)?.peer
                    val self = target.id == own
                    val title = when (target) {
                        is SearchTarget.Group -> target.name
                        is SearchTarget.Account -> if (self) stringResource(R.string.message_self) else target.peer.name
                    }
                    Row(Modifier.fillMaxWidth().clickable {
                        when (target) {
                            is SearchTarget.Account -> phone.open(target.peer, hit.chat)
                            is SearchTarget.Group -> hit.chat?.let { phone.groups.openMatch(target.id, it) }
                        }
                    }.padding(16.dp), verticalAlignment = Alignment.CenterVertically) {
                        Avatar(title, peer?.nearby == true, self)
                        Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                            Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            if (hit.chat == null && peer != null && peer.originalName != title) {
                                Text(peer.originalName, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            val detail = when {
                                target is SearchTarget.Group -> stringResource(R.string.groups) + " · " + target.id.take(10)
                                hit.chat == null -> target.id
                                else -> target.id.take(10)
                            }
                            Text(detail, style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
                        }
                        val found = hit.chat?.matches
                        if (found != null) {
                            Text(found.ids.size.toString() + if (found.truncated) "+" else "", color = colors.primary)
                            Icon(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.jump_to_message))
                        } else {
                            if (peer?.nearby == true) Text(stringResource(R.string.nearby), color = colors.primary)
                            Icon(Icons.AutoMirrored.Filled.ArrowForward, null)
                        }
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
                TextButton(enabled = next != null, onClick = { if (next != null) { pages = pages + next; turn++ } }) {
                    Text(stringResource(R.string.next_page))
                }
            }
        }
    }
}
