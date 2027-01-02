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
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.*

private fun GroupRoute.label() = when (this) {
    GroupRoute.WAITING -> R.string.group_waiting
    GroupRoute.UPGRADE -> R.string.group_upgrade
    GroupRoute.RECONCILING -> R.string.group_updating
    GroupRoute.LINKED_DEVICE -> R.string.group_sibling
    GroupRoute.LOCAL -> null
}

private fun OperationState.label() = when (this) {
    OperationState.COMMITTED -> R.string.group_committed
    OperationState.ACCEPTED -> R.string.group_accepted
    OperationState.WAITING -> R.string.group_waiting
    OperationState.RECONCILING -> R.string.group_updating
    OperationState.ATTENTION -> R.string.group_attention
    OperationState.REJECTED -> R.string.group_rejected
    OperationState.CANCELLED -> R.string.group_cancelled
}

private fun GroupAction.label(temporary: Boolean = false) = when (this) {
    GroupAction.ACCEPT -> R.string.group_accept
    GroupAction.DECLINE -> R.string.group_decline
    GroupAction.INVITE -> R.string.group_invite
    GroupAction.RENAME -> R.string.group_rename
    GroupAction.LEAVE -> R.string.group_leave
    GroupAction.DISSOLVE -> if (temporary) R.string.temp_end else R.string.group_dissolve
    GroupAction.TRANSFER -> R.string.group_transfer
    GroupAction.REMOVE -> R.string.group_remove
}

private data class Confirm(val action: GroupAction, val member: GroupMember? = null)

@Composable
internal fun GroupChat(
    ui: GroupView, groups: GroupController, forwarding: ForwardController,
    files: AttachmentController, clipboard: MessageClipboard, timers: TextTimers,
    reveals: ProtectedMessages, history: LocalHistory, followUps: FollowUpController,
    meetings: GroupMeetings, translations: ChatTranslations, online: Boolean, chooseGroupPhoto: () -> Unit,
) {
    val colors = LocalMeshColors.current
    val info = ui.info
    val page = ui.timeline
    val list = rememberLazyListState()
    val visible = visibleRows(page, groups::retry)
    val byId = remember(visible) { visible.associateBy { it.id } }
    if (info?.role?.readable == true) ProtectedViewer(reveals, info.id, byId)
    val available = !ui.saving && !ui.loading
    val selection = info?.let { history.selection(it.id) }
    var clearing by remember(ui.id) { mutableStateOf<ClearRequest?>(null) }
    clearing?.let { request ->
        ClearHistoryDialog(history, request, selection, info?.name.orEmpty()) { clearing = null }
    }
    val targets = remember(visible, info?.role) {
        if (info?.role?.active == true) visible.filterNot { it.unavailable }.map { it.id } else emptyList()
    }
    val reactions = rememberReactions(checkNotNull(ui.id), targets, page.window?.historyRevision, groups.reactions)
    val scope = rememberCoroutineScope()
    var saving by remember { mutableStateOf(false) }
    var notice by remember { mutableStateOf<Int?>(null) }
    var picking by remember(info?.role) { mutableStateOf<String?>(null) }
    var copying by remember(info?.role, page.anchor) { mutableStateOf<String?>(null) }
    var forwardingId by remember(info?.role) { mutableStateOf<String?>(null) }
    var record by remember(ui.id, info?.role) { mutableStateOf<String?>(null) }
    var recalling by remember(info?.role) { mutableStateOf<String?>(null) }
    fun favorite(ids: Set<String>) {
        if (saving || info == null) return
        saving = true
        scope.launch {
            try {
                notice = if (groups.favorite(info.id, page.anchor, ids)) R.string.favorite_saved else R.string.favorite_error
            } finally { saving = false }
        }
    }
    copying?.let { initial ->
        CopyPicker(initial, checkNotNull(ui.id), page, visible, clipboard, { copying = null }) { notice = it }
    }
    picking?.let { initial ->
        MessagePicker(initial, visible, close = { picking = null }) { ids ->
            picking = null
            favorite(ids)
        }
    }
    forwardingId?.let { initial ->
        ForwardPicker(initial, checkNotNull(ui.id), visible, forwarding) { forwardingId = null }
    }
    record?.let { id ->
        ForwardedViewer(checkNotNull(ui.id), id, byId[id], forwarding) { record = null }
    }
    recalling?.let { id ->
        AlertDialog(onDismissRequest = { recalling = null }, title = { Text(stringResource(R.string.recall_title)) },
            text = { Text(stringResource(R.string.recall_detail)) },
            confirmButton = {
                TextButton(enabled = available && id in targets, onClick = {
                    recalling = null
                    groups.recall(id)
                }) { Text(stringResource(R.string.recall), color = colors.destructive) }
            },
            dismissButton = { TextButton(onClick = { recalling = null }) { Text(stringResource(R.string.close)) } })
    }
    var menu by remember(info?.role) { mutableStateOf(false) }
    var members by remember(info?.role) { mutableStateOf(false) }
    var confirm by remember(info?.role) { mutableStateOf<Confirm?>(null) }
    var reload by remember { mutableStateOf(false) }
    var searching by remember(info?.role) {
        mutableStateOf(info?.role?.readable == true && ui.openingMatch != null)
    }
    var details by remember(info?.role) { mutableStateOf(false) }
    val photo = groups.photos.returned
    val shared = info?.takeIf { it.role.active && it.temporary == null }
    val showingDetails = shared != null && (details || photo != null)
    if (shared != null && showingDetails) key(photo, shared.role) {
        GroupSettingsDialog(groups, shared.name, ui.metadata, photo, chooseGroupPhoto) {
            groups.photos.dismiss()
            details = false
        }
    }

    if (info?.role?.readable == true && available && !searching && !menu && !members && !showingDetails && record == null &&
        confirm == null && !reload && picking == null && copying == null && forwardingId == null &&
        recalling == null && reveals.current == null && page.messages.any { it.unread }) {
        VisibleReads(info.id, page, list, groups::markVisible)
    }

    BackHandler { groups.back() }
    LaunchedEffect(page.scrollRequest) {
        if (page.scrollRequest > 0 && visible.isNotEmpty()) {
            page.position(visible)?.let { list.scrollToItem(it) }
        }
    }
    Column(Modifier.fillMaxSize()) {
        if (searching) {
            ConversationSearch(!available, groups::findMessages, groups::page,
                ui.openingMatch, groups::consumedMatch) { searching = false }
        } else Row(Modifier.fillMaxWidth().padding(vertical = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = groups::back, enabled = !ui.saving) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.groups))
            }
            if (shared != null && ui.metadata?.cover?.content != null) {
                IconButton(enabled = available, onClick = { details = true }) {
                    Portrait(ui.metadata.cover?.content, shared.name, R.string.group_photo, compact = true)
                }
            }
            Column(Modifier.weight(1f)) {
                Text(info?.name?.takeIf { it.isNotBlank() } ?: stringResource(R.string.groups), style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (info != null) {
                    val label = info.route.label()?.takeIf { info.role.active } ?: info.role.label()
                    Text(stringResource(label), color = colors.muted_foreground, style = MaterialTheme.typography.bodySmall)
                }
            }
            if (online && info?.role?.active == true && info.id !in meetings.invites) Box {
                var choosing by remember(info.id) { mutableStateOf(false) }
                IconButton(onClick = { choosing = true }, enabled = available) {
                    Icon(Icons.Default.Call, stringResource(R.string.meeting_start))
                }
                DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
                    for (mode in MeetingMode.entries) {
                        DropdownMenuItem(text = { Text(stringResource(mode.label())) },
                            onClick = { choosing = false; meetings.enter(info.id, info.name, null, mode) })
                    }
                }
            }
            if (info?.role?.readable == true) IconButton(onClick = { searching = true }, enabled = available) {
                Icon(Icons.Default.Search, stringResource(R.string.search_chat))
            }
            if (info != null && (info.role.active || selection != null)) Box {
                IconButton(onClick = { menu = true }, enabled = available) {
                    Icon(Icons.Default.MoreVert, stringResource(R.string.group_manage))
                }
                DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                    if (info.role.active) {
                        DropdownMenuItem(text = { Text(stringResource(R.string.group_members)) },
                            onClick = { menu = false; members = true })
                        if (info.temporary == null) {
                            DropdownMenuItem(text = { Text(stringResource(R.string.group_information)) },
                                onClick = { menu = false; details = true })
                            DropdownMenuItem(text = {
                                Text(stringResource(if (info.muted) R.string.group_unmute else R.string.group_mute))
                            }, onClick = { menu = false; groups.toggleMute() })
                        }
                        val actions = if (info.role == GroupRole.OWNER)
                            listOfNotNull(GroupAction.RENAME, GroupAction.INVITE.takeUnless { info.temporary?.fixedPair == true },
                                GroupAction.DISSOLVE) else listOf(GroupAction.LEAVE)
                        actions.forEach { action ->
                            DropdownMenuItem(text = { Text(stringResource(action.label(info.temporary != null))) },
                                onClick = { menu = false; confirm = Confirm(action) })
                        }
                    }
                    if (selection != null) DropdownMenuItem(
                        text = { Text(stringResource(R.string.history_action), color = colors.destructive) },
                        onClick = { menu = false; clearing = selection },
                    )
                }
            }
        }
        HorizontalDivider()
        if (online && info?.role?.active == true) meetings.invites[info.id]?.let { invite ->
            Button(onClick = { meetings.enter(info.id, info.name, invite) }, enabled = available,
                modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp)) {
                Text(stringResource(R.string.meeting_join))
            }
        }
        info?.temporary?.let { TemporaryNotice(it, info.role == GroupRole.INVITED) }
        if (!searching && shared != null) ui.metadata?.announcement?.content?.let { text ->
            TextButton(enabled = available, onClick = { details = true }, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.group_announcement) + " · " + text,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
        if (!searching) info?.firstUnread?.let { id ->
            TextButton(onClick = { groups.page(id) }, enabled = available) {
                Text(stringResource(R.string.first_unread, info.unread.toInt()))
            }
        }
        if (!available) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (targets.isNotEmpty() && !reactions.loading && !reactions.batch.complete) {
            TextButton(onClick = { reactions.turn++ }) {
                Text(stringResource(if (reactions.batch.failed) R.string.reactions_retry else R.string.reactions_more))
            }
        }
        notice?.let { TextButton(onClick = { notice = null }) { Text(stringResource(it)) } }
        ui.error?.let { error ->
            Row(verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = groups::retry, modifier = Modifier.weight(1f)) {
                    Text(stringResource(error), color = colors.destructive)
                }
                if (ui.unsaved != null) TextButton(onClick = { reload = true }) {
                    Text(stringResource(R.string.group_reload))
                }
            }
        }
        val pending = ui.pending.firstOrNull { it.state == OperationState.ATTENTION } ?: ui.pending.firstOrNull()
        val status = pending ?: ui.last
        if (status != null) {
            Text(stringResource(status.state.label()), style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                color = if (status.state == OperationState.REJECTED || status.state == OperationState.ATTENTION)
                    colors.destructive else colors.muted_foreground)
        }
        if (info?.role == GroupRole.UNKNOWN && ui.error == null) {
            TextButton(onClick = groups::retry, enabled = available, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.try_again))
            }
        }
        if (info?.role == GroupRole.INVITED) {
            Column(Modifier.padding(20.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.group_consent))
                Button(onClick = { groups.act(GroupAction.ACCEPT) }, enabled = available && pending == null,
                    modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.group_accept)) }
                OutlinedButton(onClick = { confirm = Confirm(GroupAction.DECLINE) }, enabled = available && pending == null,
                    modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.group_decline)) }
            }
        }
        if (info?.role?.readable == true) {
            LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list, reverseLayout = true,
                contentPadding = PaddingValues(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                items(visible.asReversed(), key = { it.id }) { row ->
                    MessageBubble(row, row.replyTo?.let { byId[it] }, false, page.focus == row.id,
                        groups::page, !available || saving, group = true, reactions = reactions.batch,
                        reveal = { row.protection?.let { reveals.begin(info.id, row.id, it) } },
                        openRecord = { record = row.id },
                        openFile = { files.open(info.id, info.name, row) },
                        loadSticker = { files.stickerPreview(info.id, row.id) },
                        followUps = followUps.takeIf { info.temporary == null }, source = info.id,
                        translate = translations.takeIf { info.role.active && info.temporary == null },
                        react = if (info.role.active) ({ emoji, remove -> groups.react(row.id, emoji, remove) }) else null,
                        recall = if (info.role.active) ({ recalling = row.id }) else null,
                        pick = if (info.role.active && info.temporary == null) ({ picking = row.id }) else null,
                        copy = if (info.role.active && info.temporary == null) ({ copying = row.id }) else null,
                        favorite = if (info.role.active && info.temporary == null) ({ favorite(setOf(row.id)) }) else null,
                        forward = if (info.role.active && info.temporary == null) ({ forwardingId = row.id }) else null,
                        reply = if (!row.unavailable && ui.editor != null && available)
                            ({ groups.edit(ui.editor.reply(row.id)) }) else null)
                }
                if (page.hasEarlier) item {
                    TextButton(onClick = { groups.page(visible.firstOrNull()?.id) }, enabled = available) {
                        Text(stringResource(R.string.older_messages))
                    }
                }
                if (visible.isEmpty()) item {
                    Text(stringResource(R.string.encrypted), color = colors.muted_foreground,
                        style = MaterialTheme.typography.bodySmall)
                }
            }
            if (page.anchor != null) Row {
                if (page.hasLater) TextButton(onClick = { groups.page(visible.lastOrNull()?.id) }, enabled = available) {
                    Text(stringResource(R.string.later_messages))
                }
                TextButton(onClick = { groups.page(null) }, enabled = available) { Text(stringResource(R.string.latest_messages)) }
            }
            val editor = ui.editor
            if (info.role.active && editor != null) {
                HorizontalDivider()
                ChatEditor(editor, byId, available, !online, ui.loading, ui.saving,
                    available && editor.valid && info.route != GroupRoute.UPGRADE, groups::page, groups::edit, groups::send,
                    attach = if (info.temporary == null && info.route != GroupRoute.UPGRADE)
                        ({ files.open(info.id, info.name, imageProtection = editor.protection) }) else null,
                    members = if (info.route == GroupRoute.UPGRADE) null else ({ groups.members(info.id) }),
                    translate = if (info.temporary == null && info.route != GroupRoute.UPGRADE)
                        ({ translations.draft(info.id, editor, groups::edit) }) else null,
                    timer = if (info.temporary == null && info.route != GroupRoute.UPGRADE)
                        TimerTarget(info.id, timers) else null)
            }
        }
    }
    if (members && info != null) MemberList(info, groups, { members = false }) {
        members = false
        confirm = it
    }
    if (reload) AlertDialog(onDismissRequest = { reload = false },
        title = { Text(stringResource(R.string.group_reload)) }, text = { Text(stringResource(R.string.group_discard)) },
        confirmButton = { TextButton(onClick = { reload = false; groups.reloadDraft() }) { Text(stringResource(R.string.group_reload)) } },
        dismissButton = { TextButton(onClick = { reload = false }) { Text(stringResource(R.string.cancel)) } })
    val choice = confirm
    if (choice != null && info != null) {
        if (choice.action == GroupAction.INVITE) GroupPicker(groups, false, false, null) { confirm = null }
        else ConfirmAction(choice, info, groups) { confirm = null }
    }
}

@Composable
private fun MemberList(info: GroupInfo, groups: GroupController, close: () -> Unit, select: (Confirm) -> Unit) {
    var loading by remember { mutableStateOf(true) }
    var members by remember { mutableStateOf<List<GroupMember>?>(null) }
    LaunchedEffect(info.id) {
        members = groups.members(info.id)
        loading = false
    }
    AlertDialog(onDismissRequest = close, title = { Text(stringResource(R.string.group_members)) },
        text = {
            Column {
                if (loading) LinearProgressIndicator(Modifier.fillMaxWidth())
                else if (members == null) Text(stringResource(R.string.group_failed))
                LazyColumn(Modifier.heightIn(max = 360.dp)) {
                    items(members.orEmpty(), key = { it.accountId }) { member ->
                        Column(Modifier.padding(vertical = 8.dp)) {
                            member.name?.let { Text(it, fontWeight = FontWeight.SemiBold) }
                            Text(member.accountId, style = MaterialTheme.typography.bodySmall)
                            if (member.owner) Text(stringResource(R.string.group_owner))
                            if (!member.selfAccount && info.role == GroupRole.OWNER && info.temporary?.fixedPair != true) {
                                for (action in listOfNotNull(GroupAction.TRANSFER.takeIf { info.temporary == null }, GroupAction.REMOVE)) {
                                    TextButton(onClick = { select(Confirm(action, member)) }) { Text(stringResource(action.label())) }
                                }
                            }
                        }
                        HorizontalDivider()
                    }
                }
            }
        }, confirmButton = { TextButton(onClick = close) { Text(stringResource(R.string.close)) } })
}

@Composable
private fun ConfirmAction(choice: Confirm, info: GroupInfo, groups: GroupController, close: () -> Unit) {
    val action = choice.action
    var name by remember { mutableStateOf(info.name) }
    val label = action.label(info.temporary != null)
    AlertDialog(onDismissRequest = close, title = { Text(stringResource(label)) }, text = {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            if (action == GroupAction.RENAME) OutlinedTextField(name, { if (it.toByteArray().size <= 16384) name = it },
                singleLine = true, label = { Text(stringResource(R.string.group_name)) })
            else {
                Text(info.name)
                choice.member?.let { member ->
                    member.name?.let { Text(it) }
                    Text(member.accountId)
                }
                Text(stringResource(when {
                    action != GroupAction.DISSOLVE -> R.string.group_all_devices
                    info.temporary != null -> R.string.temp_confirm
                    else -> R.string.group_dissolve_confirm
                }))
            }
        }
    }, confirmButton = {
        TextButton(onClick = {
            groups.act(action, if (action == GroupAction.RENAME) name else choice.member?.accountId)
            close()
        }, enabled = action != GroupAction.RENAME || name.isNotBlank() && name.trim() != info.name) {
            Text(stringResource(label))
        }
    }, dismissButton = { TextButton(onClick = close) { Text(stringResource(R.string.cancel)) } })
}
