package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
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
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.FavoriteAttachmentRef
import uniffi.mesh_talk_mobile.FavoriteLine
import uniffi.mesh_talk_mobile.FavoriteCard
import uniffi.mesh_talk_mobile.FavoritePage
import uniffi.mesh_talk_mobile.FavoriteVersion

@Composable
internal fun Favorites(
    revision: ULong, controller: FavoriteController, files: AttachmentController,
    position: FavoritePosition, back: () -> Unit,
) {
    BackHandler(onBack = back)
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val colors = LocalMeshColors.current
    var input by remember { mutableStateOf(position.query) }
    var query by remember { mutableStateOf(position.query) }
    // Core may cut a page early at the byte limit. Reuse actual offsets.
    var offsets by remember { mutableStateOf(position.offsets) }
    var request by remember { mutableLongStateOf(0) }
    var result by remember { mutableStateOf<FavoritePage?>(null) }
    var loading by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<FavoriteVersion?>(null) }
    var edit by remember { mutableStateOf<FavoriteEdit?>(null) }

    LaunchedEffect(query, offsets, request, revision) {
        loading = true
        result = null
        val page = controller.load(query, offsets.last())
        result = page
        loading = false
        if (page != null && page.items.isEmpty() && offsets.size > 1) offsets = offsets.dropLast(1)
        page?.refreshAfterMs?.let {
            delay(it.coerceAtMost(Long.MAX_VALUE.toULong()).toLong())
            result = null
            request++
        }
    }
    fun change(write: suspend () -> Boolean) {
        if (saving) return
        saving = true
        scope.launch {
            try {
                failed = !write()
                if (!failed) {
                    edit = null
                    deleting = null
                }
                request++
            } finally {
                saving = false
            }
        }
    }

    Column(Modifier.fillMaxSize()) {
        Surface(color = colors.card) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back_chats)) }
                Text(stringResource(R.string.favorites), style = MaterialTheme.typography.titleLarge, modifier = Modifier.weight(1f))
                IconButton(enabled = !loading && offsets.size > 1, onClick = { offsets = offsets.dropLast(1) }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.previous_page))
                }
                IconButton(enabled = !loading && result?.more == true, onClick = {
                    val count = result?.items?.size ?: 0
                    if (count > 0) offsets = offsets + (offsets.last() + count.toUInt())
                }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.next_page))
                }
            }
        }
        Row(Modifier.padding(horizontal = 14.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(value = input, onValueChange = { if (it.codePointCount(0, it.length) <= 200) input = it },
                modifier = Modifier.weight(1f), label = { Text(stringResource(R.string.search_favorites)) }, singleLine = true)
            IconButton(onClick = {
                focus.clearFocus()
                query = input.trim()
                offsets = listOf(0u)
                failed = false
                request++
            }) { Icon(Icons.Default.Search, stringResource(R.string.search_favorites)) }
        }
        if (loading || saving) LinearProgressIndicator(Modifier.fillMaxWidth())
        val page = result
        if (!loading && page == null) {
            TextButton(onClick = { request++ }) { Text(stringResource(R.string.favorite_error)) }
        } else if (page != null && page.items.isEmpty()) {
            Text(stringResource(R.string.favorites_empty), Modifier.padding(20.dp), color = colors.muted_foreground)
        }
        if (failed && deleting == null && edit == null) {
            Text(stringResource(R.string.favorite_error), color = colors.destructive, modifier = Modifier.padding(12.dp))
        }
        key(query, offsets.last()) {
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), contentPadding = PaddingValues(14.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)) {
                items(page?.items.orEmpty(), key = { it.version.id }) { item ->
                    FavoriteRow(item, onEdit = { id -> edit = FavoriteEdit(item, id); failed = false },
                        onDelete = { deleting = item.version; failed = false },
                        onFile = { line ->
                            if (!loading && !saving && result === page) {
                                controller.open(FavoritePosition(query, offsets))
                                files.openFavorite(
                                    FavoriteAttachmentRef(query, offsets.last(), item.version, line.messageId),
                                    checkNotNull(line.attachment), item.sourceLabel,
                                )
                            }
                        })
                }
            }
        }
    }

    deleting?.let { version ->
        AlertDialog(
            onDismissRequest = { if (!saving) deleting = null },
            title = { Text(stringResource(R.string.favorite_remove_confirm)) },
            text = { Text(stringResource(if (failed) R.string.favorite_error else R.string.favorite_remove_detail)) },
            confirmButton = {
                TextButton(enabled = !saving, onClick = { change { controller.remove(version) } }) {
                    Text(stringResource(R.string.favorite_remove), color = colors.destructive)
                }
            },
            dismissButton = {
                TextButton(enabled = !saving, onClick = { deleting = null }) { Text(stringResource(R.string.close)) }
            },
        )
    }
    edit?.let { draft ->
        AlertDialog(
            onDismissRequest = { if (!saving) edit = null },
            title = { Text(stringResource(if (draft.noteId == null) R.string.favorite_edit else R.string.favorite_note)) },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (draft.noteId != null) {
                        OutlinedTextField(value = draft.notes[draft.noteId].orEmpty(),
                            onValueChange = { edit = draft.withNote(it) },
                            enabled = !saving, label = { Text(stringResource(R.string.favorite_note)) }, maxLines = 6)
                    } else {
                        OutlinedTextField(value = draft.title,
                            onValueChange = { if (it.codePointCount(0, it.length) <= 200) edit = draft.copy(title = it) },
                            enabled = !saving, label = { Text(stringResource(R.string.favorite_title)) }, singleLine = true)
                        OutlinedTextField(value = draft.description,
                            onValueChange = { if (it.codePointCount(0, it.length) <= 4000) edit = draft.copy(description = it) },
                            enabled = !saving, label = { Text(stringResource(R.string.favorite_description)) }, maxLines = 6)
                    }
                    if (failed) Text(stringResource(R.string.favorite_error), color = colors.destructive)
                }
            },
            confirmButton = {
                TextButton(enabled = !saving, onClick = { change { controller.update(draft) } }) {
                    Text(stringResource(R.string.favorite_save))
                }
            },
            dismissButton = {
                TextButton(enabled = !saving, onClick = { edit = null }) { Text(stringResource(R.string.close)) }
            },
        )
    }
}

@Composable
private fun FavoriteRow(
    item: FavoriteCard, onEdit: (String?) -> Unit, onDelete: () -> Unit, onFile: (FavoriteLine) -> Unit,
) {
    val colors = LocalMeshColors.current
    Surface(color = colors.card, shape = MaterialTheme.shapes.large, modifier = Modifier.fillMaxWidth()) {
        Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(item.title.ifBlank { item.sourceLabel }, style = MaterialTheme.typography.titleMedium)
            if (item.title.isNotBlank()) Text(item.sourceLabel, color = colors.muted_foreground)
            if (item.description.isNotBlank()) Text(item.description, style = MaterialTheme.typography.bodyMedium)
            item.messages.forEach { line ->
                Text(line.sender, style = MaterialTheme.typography.labelMedium, color = colors.primary)
                if (line.unavailable) Text(stringResource(R.string.message_unavailable), color = colors.muted_foreground)
                else if (line.attachment != null) OutlinedButton(onClick = { onFile(line) }) {
                    Text(stringResource(R.string.file_card, checkNotNull(line.attachment).name))
                } else SelectionContainer { Text(line.text) }
                val note = item.notes[line.messageId]
                if (note != null) Text(note, style = MaterialTheme.typography.bodySmall)
                if (!line.unavailable) TextButton(onClick = { onEdit(line.messageId) }) {
                    Text(stringResource(if (note == null) R.string.favorite_note_add else R.string.favorite_note_edit))
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End) {
                TextButton(onClick = { onEdit(null) }) { Text(stringResource(R.string.favorite_edit)) }
                TextButton(onClick = onDelete) { Text(stringResource(R.string.favorite_remove), color = colors.destructive) }
            }
        }
    }
}
