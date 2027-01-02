package org.octopusgarage.meshtalk

import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.*

private sealed interface DrivePrompt {
    data class Name(val item: DriveItem?) : DrivePrompt
    data class Purge(val item: DriveItem) : DrivePrompt
}

@Composable
internal fun DriveScreen(
    view: DriveView, drive: DriveController, pickFile: () -> Unit, pickFolder: () -> Unit,
    export: (String) -> Unit,
) {
    if (view.pane != null && !view.busy) {
        DriveSharingScreen(view, drive)
        return
    }
    val at = view.location
    val moving = view.moving
    val context = LocalContext.current
    val parent = view.page?.trail?.dropLast(1)?.lastOrNull()?.id.orEmpty()
    var prompt by remember(view) { mutableStateOf<DrivePrompt?>(null) }
    var query by remember(at) { mutableStateOf(at.query) }
    fun back() {
        when {
            view.busy -> drive.close()
            view.review != null -> drive.dismissReview()
            at.query.isNotEmpty() -> drive.browse(at.copy(query = "", offset = 0u))
            at.parent.isNotEmpty() -> drive.browse(DriveLocation(parent))
            at.trash -> drive.browse(DriveLocation())
            moving != null -> drive.move(null)
            else -> drive.close()
        }
    }
    BackHandler(onBack = ::back)
    Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = ::back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back)) }
        val title = view.page?.trail?.lastOrNull()?.name ?: stringResource(
            if (at.trash) R.string.drive_trash else R.string.drive_title)
        Text(title, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge,
            maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (!view.busy && view.review == null) {
            IconButton(onClick = { drive.browse(at) }) {
                Icon(Icons.Default.Refresh, stringResource(R.string.transfer_refresh))
            }
        }
    }
    if (view.busy) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        if (drive.copied > 0) Text(stringResource(R.string.file_bytes, drive.copied), Modifier.padding(16.dp))
        TextButton(onClick = { drive.close() }) { Text(stringResource(R.string.cancel)) }
        return
    }
    view.review?.let {
        ReviewDriveFile(it, drive)
        return
    }
    key(at) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp)) {
            item {
                view.error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                view.notice?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.primary) }
                if (moving != null) {
                    Text(stringResource(R.string.drive_moving, moving.name))
                    Row {
                        Button(enabled = moving.id != at.parent && moving.parent != at.parent,
                            onClick = { drive.edit(DriveEdit.Move(moving.key(), at.parent)) }) {
                            Text(stringResource(R.string.drive_here))
                        }
                        TextButton(onClick = { drive.move(null) }) { Text(stringResource(R.string.cancel)) }
                    }
                } else {
                    if (at == DriveLocation()) {
                        Text(stringResource(R.string.drive_detail), style = MaterialTheme.typography.bodyMedium)
                        view.page?.let {
                            Text(Formatter.formatFileSize(context, it.bytes.toLong()), style = MaterialTheme.typography.labelMedium)
                        }
                    }
                    OutlinedTextField(query, { if (it.toByteArray().size <= 255) query = it },
                        label = { Text(stringResource(R.string.drive_search)) }, singleLine = true,
                        modifier = Modifier.fillMaxWidth(), trailingIcon = {
                            IconButton(onClick = { drive.browse(at.copy(query = query.trim(), offset = 0u)) }) {
                                Icon(Icons.Default.Search, stringResource(R.string.drive_find))
                            }
                        })
                    if (!at.trash && at.query.isEmpty() && view.page != null) {
                        Row(Modifier.horizontalScroll(rememberScrollState())) {
                            TextButton(onClick = { drive.pick(DrivePicker.File, launch = pickFile) }) {
                                Text(stringResource(R.string.drive_import))
                            }
                            TextButton(onClick = { drive.pick(DrivePicker.Folder, launch = pickFolder) }) {
                                Text(stringResource(R.string.drive_import_tree))
                            }
                            TextButton(onClick = { prompt = DrivePrompt.Name(null) }) {
                                Text(stringResource(R.string.drive_new))
                            }
                            TextButton(onClick = { drive.browse(DriveLocation(trash = true)) }) {
                                Text(stringResource(R.string.drive_trash))
                            }
                        }
                        if (at.parent.isEmpty()) TextButton(onClick = { drive.sharing.network() }) {
                            Text(stringResource(R.string.drive_network))
                        }
                    }
                }
            }
            val page = view.page ?: return@LazyColumn
            val entries = page.items.filter { moving == null || it.folder && it.id != moving.id }
            if (entries.isEmpty()) item { Text(stringResource(R.string.drive_empty), Modifier.padding(vertical = 16.dp)) }
            items(entries, key = { it.id }) { entry ->
                DriveRow(entry, at.trash, moving != null, drive, export) { prompt = it }
            }
            item {
                Row {
                    if (at.offset > 0u) TextButton(onClick = { drive.browse(at.copy(offset = at.offset - 100u)) }) {
                        Text(stringResource(R.string.previous_page))
                    }
                    if (page.more) TextButton(onClick = { drive.browse(at.copy(offset = at.offset + 100u)) }) {
                        Text(stringResource(R.string.next_page))
                    }
                }
            }
        }
    }
    prompt?.let { request ->
        DriveDialog(request, at.parent, { prompt = null }, drive::edit)
    }
}

@Composable
private fun DriveRow(
    entry: DriveItem, trash: Boolean, moving: Boolean, drive: DriveController,
    export: (String) -> Unit, ask: (DrivePrompt) -> Unit,
) {
    var menu by remember(entry) { mutableStateOf(false) }
    fun select(action: () -> Unit) {
        menu = false
        action()
    }
    ListItem(
        modifier = Modifier.clickable {
            if (entry.folder && !trash) drive.browse(DriveLocation(entry.id)) else menu = true
        },
        headlineContent = { Text(entry.name, maxLines = 2, overflow = TextOverflow.Ellipsis) },
        supportingContent = { Text(if (entry.folder) stringResource(R.string.drive_folder)
            else Formatter.formatFileSize(LocalContext.current, entry.size.toLong()) +
                if (entry.shared) " · " + stringResource(R.string.drive_shared) else "") },
        trailingContent = {
            if (!moving) Box {
                IconButton(onClick = { menu = true }) {
                    Icon(Icons.Default.MoreVert, stringResource(R.string.drive_action, entry.name))
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    if (trash) {
                        DropdownMenuItem({ Text(stringResource(R.string.drive_restore)) },
                            { select { drive.edit(DriveEdit.Restore(entry.key())) } })
                        DropdownMenuItem({ Text(stringResource(R.string.drive_purge)) },
                            { select { ask(DrivePrompt.Purge(entry)) } })
                    } else {
                        if (!entry.folder) DropdownMenuItem({ Text(stringResource(R.string.file_save_as)) }, {
                            select { drive.pick(DrivePicker.Export, entry) { export(entry.name) } }
                        }, enabled = entry.size <= MAX_ATTACHMENT_BYTES.toULong())
                        if (!entry.folder) DropdownMenuItem({ Text(stringResource(R.string.drive_access)) },
                            { select { drive.sharing.details(entry) } })
                        DropdownMenuItem({ Text(stringResource(R.string.drive_rename)) },
                            { select { ask(DrivePrompt.Name(entry)) } })
                        DropdownMenuItem({ Text(stringResource(R.string.drive_move)) },
                            { select { drive.move(entry) } })
                        DropdownMenuItem({ Text(stringResource(R.string.drive_move_trash)) },
                            { select { drive.edit(DriveEdit.Trash(entry.key())) } })
                    }
                }
            }
        },
    )
    HorizontalDivider()
}

@Composable
private fun DriveDialog(prompt: DrivePrompt, parent: String, dismiss: () -> Unit, edit: (DriveEdit) -> Unit) {
    var name by remember(prompt) { mutableStateOf((prompt as? DrivePrompt.Name)?.item?.name.orEmpty()) }
    val target = when (prompt) {
        is DrivePrompt.Name -> if (prompt.item == null) R.string.drive_new else R.string.drive_rename
        is DrivePrompt.Purge -> R.string.drive_purge
    }
    AlertDialog(onDismissRequest = dismiss, title = { Text(stringResource(target)) },
        text = {
            when (prompt) {
                is DrivePrompt.Purge -> Text(stringResource(R.string.drive_purge_detail, prompt.item.name))
                is DrivePrompt.Name -> OutlinedTextField(name, { if (it.toByteArray().size <= 255) name = it },
                    label = { Text(stringResource(R.string.drive_name)) }, singleLine = true)
            }
        },
        confirmButton = {
            TextButton(enabled = prompt is DrivePrompt.Purge || name.isNotBlank(), onClick = {
                dismiss()
                edit(when (prompt) {
                    is DrivePrompt.Purge -> DriveEdit.Purge(prompt.item.key())
                    is DrivePrompt.Name -> prompt.item?.let { DriveEdit.Rename(it.key(), name.trim()) }
                        ?: DriveEdit.Folder(parent, name.trim())
                })
            }) { Text(stringResource(if (prompt is DrivePrompt.Purge) target else R.string.save)) }
        }, dismissButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.cancel)) } })
}

@Composable
private fun ReviewDriveFile(review: DriveReview, drive: DriveController) {
    val file = review.export
    val action = when {
        file != null -> R.string.file_save_as
        review.folder != null -> R.string.drive_import_tree
        else -> R.string.drive_import
    }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(18.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        item {
            Text(file?.name ?: review.document.name, style = MaterialTheme.typography.titleMedium)
            if (file != null) Text(review.document.name)
            (file?.size?.toLong() ?: review.document.bytes)?.let { Text(stringResource(R.string.file_bytes, it)) }
            review.folder?.let { Text(stringResource(R.string.drive_check_tree, it.entries.size)) }
            Row {
                Button(onClick = drive::confirm) { Text(stringResource(action)) }
                TextButton(onClick = drive::dismissReview) { Text(stringResource(R.string.cancel)) }
            }
        }
        review.folder?.let { plan ->
            items(plan.entries) { part -> Text(part.names.joinToString("/") + if (part.document.directory) "/" else "") }
        }
    }
}
