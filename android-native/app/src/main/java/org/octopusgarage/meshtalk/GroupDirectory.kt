package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.*

internal fun GroupRole.label() = when (this) {
    GroupRole.OWNER -> R.string.group_owner
    GroupRole.MEMBER -> R.string.group_member
    GroupRole.INVITED -> R.string.group_invited
    GroupRole.DISSOLVED -> R.string.group_dissolved
    GroupRole.LEFT -> R.string.group_left
    GroupRole.UNKNOWN -> R.string.group_updating
}

@Composable
internal fun GroupDirectory(view: GroupView, groups: GroupController, invitations: Set<String>, online: Boolean, enable: () -> Unit) {
    val colors = LocalMeshColors.current
    var create by remember { mutableStateOf(false) }
    BackHandler { groups.back() }
    val page = view.page
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(stringResource(R.string.groups), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
            if (online) {
                TextButton(onClick = { create = true }) {
                    Text(stringResource(R.string.group_new))
                }
            } else TextButton(onClick = enable) { Text(stringResource(R.string.enable_nearby)) }
        }
        if (view.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
        view.error?.let { error ->
            TextButton(onClick = groups::retry) { Text(stringResource(error), color = colors.destructive) }
        }
        if (page != null) {
            if (page.items.isEmpty()) {
                Text(stringResource(R.string.group_empty), color = colors.muted_foreground, modifier = Modifier.padding(20.dp))
            }
            key(view.cursors) {
                LazyColumn(Modifier.weight(1f)) {
                    items(page.items, key = { it.id }) { row ->
                        Row(Modifier.fillMaxWidth().clickable { groups.open(row.id) }.padding(16.dp),
                            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(14.dp)) {
                            Surface(Modifier.size(44.dp), shape = CircleShape, color = colors.muted) {
                                Box(contentAlignment = Alignment.Center) {
                                    Text("#", color = colors.primary, style = MaterialTheme.typography.titleLarge)
                                }
                            }
                            Column(Modifier.weight(1f)) {
                                Text(row.name.ifBlank { stringResource(R.string.groups) }, fontWeight = FontWeight.SemiBold,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                                Text(stringResource(row.role.label()), style = MaterialTheme.typography.bodySmall,
                                    color = if (row.role == GroupRole.INVITED) colors.primary else colors.muted_foreground)
                                if (row.id in invitations && row.role.active) {
                                    Text(stringResource(R.string.meeting_join), color = colors.primary,
                                        style = MaterialTheme.typography.bodySmall)
                                }
                                if (row.muted) {
                                    Text(stringResource(R.string.group_muted, row.unread.toInt()),
                                        style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
                                }
                                row.temporary?.let { time ->
                                    Text(stringResource(R.string.temp_expires, localDateTime(time.expiresAtMs.toLong())),
                                        style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
                                }
                            }
                            if (row.attention > 0u) Badge(containerColor = colors.primary) { Text(row.attention.toString()) }
                            Icon(Icons.AutoMirrored.Filled.ArrowForward, null, tint = colors.muted_foreground)
                        }
                        HorizontalDivider(Modifier.padding(start = 74.dp))
                    }
                }
            }
            if (view.cursors.isNotEmpty() || page.next != null) {
                PageButtons(view.cursors.isNotEmpty(), page.next != null,
                    { groups.list(view.cursors.dropLast(1)) }, { page.next?.let { groups.list(view.cursors + it) } })
            }
        }
    }
    if (create || view.creating) GroupPicker(groups, true, view.creating, view.error) {
        groups.cancelCreation()
        create = false
    }
}

@Composable
internal fun PageButtons(back: Boolean, next: Boolean, previousPage: () -> Unit, nextPage: () -> Unit) {
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
        IconButton(onClick = previousPage, enabled = back) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.previous_page))
        }
        IconButton(onClick = nextPage, enabled = next) {
            Icon(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.next_page))
        }
    }
}

@Composable
internal fun GroupPicker(
    groups: GroupController, create: Boolean, busy: Boolean, error: Int?, close: () -> Unit,
) {
    val colors = LocalMeshColors.current
    var name by remember { mutableStateOf("") }
    val suggestion = stringResource(R.string.temp_title) + " · " + remember { localDateTime(System.currentTimeMillis()) }
    var rule by remember { mutableStateOf<TemporaryRule?>(null) }
    var choosingLifetime by remember { mutableStateOf(false) }
    val title = name.trim().ifEmpty { if (rule != null) suggestion else "" }
    var after by remember { mutableStateOf<String?>(null) }
    var attempt by remember { mutableStateOf(0) }
    var selected by remember { mutableStateOf(setOf<String>()) }
    var loading by remember { mutableStateOf(true) }
    var page by remember { mutableStateOf<Inbox?>(null) }
    LaunchedEffect(after, attempt) {
        loading = true
        page = groups.candidates(after)
        loading = false
    }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(if (create) R.string.group_new else R.string.group_invite)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (create) {
                    OutlinedTextField(name, { if (it.toByteArray().size <= 16384) name = it },
                        enabled = !busy, singleLine = true,
                        placeholder = { if (rule != null) Text(suggestion) },
                        label = { Text(stringResource(if (rule == null) R.string.group_name else R.string.temp_optional_title)) })
                    TextButton(enabled = !busy, onClick = { choosingLifetime = true }) {
                        val current = rule
                        val label = when {
                            current == null -> R.string.temp_title
                            current.idleMinutes != null -> R.string.temp_idle
                            current.untilMs != null -> R.string.temp_until
                            else -> R.string.temp_duration
                        }
                        Text(if (current == null) stringResource(label)
                            else stringResource(R.string.temp_title) + " · " + stringResource(label))
                    }
                }
                Text(stringResource(R.string.group_pick, selected.size), style = MaterialTheme.typography.bodySmall)
                val current = page
                if (loading || busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (!loading && current?.people.isNullOrEmpty()) TextButton(onClick = { attempt++ }) {
                    Text(stringResource(R.string.group_find))
                }
                if (current != null && !loading) {
                    key(after) {
                        LazyColumn(Modifier.weight(1f, fill = false).heightIn(max = 250.dp)) {
                            items(current.people, key = { it.accountId }) { who ->
                                val picked = who.accountId in selected
                                Row(Modifier.fillMaxWidth().clickable(enabled = !busy) {
                                    selected = when {
                                        picked -> selected - who.accountId
                                        !create -> setOf(who.accountId)
                                        selected.size < 255 -> selected + who.accountId
                                        else -> selected
                                    }
                                }.padding(vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                                    Checkbox(checked = picked, onCheckedChange = null, enabled = !busy)
                                    Column(Modifier.padding(start = 10.dp)) {
                                        Text(who.name, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        Text(who.accountId, style = MaterialTheme.typography.labelSmall,
                                            color = colors.muted_foreground)
                                    }
                                }
                            }
                        }
                    }
                    if (current.previous != null || current.next != null) {
                        PageButtons(current.previous != null && !busy, current.next != null && !busy,
                            { after = current.previous }, { after = current.next })
                    }
                }
                error?.let { Text(stringResource(it), color = colors.destructive) }
            }
        },
        dismissButton = { TextButton(onClick = close) { Text(stringResource(R.string.cancel)) } },
        confirmButton = {
            Button(enabled = !busy && selected.isNotEmpty() && (!create || title.isNotBlank()), onClick = {
                if (create) groups.create(title, selected.toList(), rule) else {
                    groups.act(GroupAction.INVITE, selected.single())
                    close()
                }
            }) { Text(stringResource(if (create) R.string.group_new else R.string.group_invite)) }
        },
    )
    if (choosingLifetime) TemporaryOptions(rule, { choosingLifetime = false }) {
        rule = it
        choosingLifetime = false
    }
}
