package org.octopusgarage.meshtalk

import android.text.format.Formatter
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.*
import java.text.DateFormat
import java.util.Date

private sealed interface SharePrompt {
    data object Enable : SharePrompt
    data class Grant(val target: DriveAudience) : SharePrompt
    data class Revoke(val grant: DriveGrant?) : SharePrompt
    data class Save(val file: SharedDriveFile) : SharePrompt
}

@Composable
internal fun DriveSharingScreen(view: DriveView, drive: DriveController) {
    val pane = checkNotNull(view.pane)
    val sharing = drive.sharing
    val account = drive.account
    var prompt by remember(pane) { mutableStateOf<SharePrompt?>(null) }
    val ask: (SharePrompt) -> Unit = { prompt = it }
    BackHandler { sharing.back(pane) }
    Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = { sharing.back(pane) }) {
            Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
        }
        val title = when (pane) {
            is DrivePane.Network -> stringResource(R.string.drive_network)
            is DrivePane.Published -> stringResource(R.string.drive_published)
            is DrivePane.Remote -> pane.peer.name.ifBlank { pane.peer.device.take(12) }
            is DrivePane.Details -> pane.file.name
            is DrivePane.Readers -> stringResource(R.string.drive_grant)
        }
        Text(title, Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
            style = MaterialTheme.typography.titleLarge)
        IconButton(onClick = { sharing.refresh(pane) }) {
            Icon(Icons.Default.Refresh, stringResource(R.string.transfer_refresh))
        }
    }
    key(pane) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp)) {
            item {
                view.error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                view.notice?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.primary) }
            }
            when (pane) {
                is DrivePane.Network -> {
                    item {
                        ServingSwitch(view.serving, sharing, ask)
                        TextButton(onClick = { sharing.published() }) { Text(stringResource(R.string.drive_published)) }
                        Text(stringResource(R.string.drive_sources), style = MaterialTheme.typography.titleMedium)
                    }
                    val page = pane.peers
                    if (page == null) item { Text(stringResource(R.string.drive_connect)) }
                    else {
                        if (page.peers.isEmpty()) item { Text(stringResource(R.string.drive_empty)) }
                        items(page.peers) { peer ->
                            ListItem(modifier = Modifier.clickable { sharing.remote(peer) },
                                headlineContent = { Text(peer.name.ifBlank { peer.account.take(12) }) },
                                supportingContent = { Text(peer.account.take(12) + " · " + peer.device.take(12)) })
                        }
                        pages(pane.offset, 50u, page.more) { sharing.network(it) }
                    }
                }
                is DrivePane.Published -> {
                    if (pane.page.items.isEmpty()) item { Text(stringResource(R.string.drive_empty)) }
                    items(pane.page.items) { entry ->
                        ListItem(modifier = Modifier.clickable { sharing.details(entry, published = true) },
                            headlineContent = { Text(entry.name) },
                            supportingContent = { Text(Formatter.formatFileSize(LocalContext.current, entry.size.toLong())) })
                    }
                    pages(pane.offset, 100u, pane.page.more) { sharing.published(it) }
                }
                is DrivePane.Remote -> {
                    item { Text(pane.peer.account + " · " + pane.peer.device.take(12), style = MaterialTheme.typography.labelMedium) }
                    if (pane.page.paused) item { Text(stringResource(R.string.drive_paused)) }
                    else if (pane.page.files.isEmpty()) item { Text(stringResource(R.string.drive_empty)) }
                    items(pane.page.files) { file ->
                        val allowed = file.sha256 != null && file.size <= MAX_ATTACHMENT_BYTES.toULong()
                        ListItem(headlineContent = { Text(file.name) },
                            supportingContent = {
                                Text(Formatter.formatFileSize(LocalContext.current, file.size.toLong()))
                                if (!allowed) Text(stringResource(R.string.drive_ineligible))
                            },
                            trailingContent = {
                                TextButton(enabled = allowed, onClick = { ask(SharePrompt.Save(file)) }) {
                                    Text(stringResource(R.string.save))
                                }
                            })
                    }
                    pages(pane.offset, 20u, pane.page.more) { sharing.remote(pane.peer, it) }
                }
                is DrivePane.Details -> accessDetails(pane, view.serving, account, sharing, ask)
                is DrivePane.Readers -> audiences(pane, account, sharing, ask)
            }
        }
    }
    prompt?.let { ShareConfirmation(it, pane, account, sharing) { prompt = null } }
}

private fun LazyListScope.pages(offset: UInt, step: UInt, more: Boolean, open: (UInt) -> Unit) {
    item {
        Row {
            if (offset >= step) TextButton(onClick = { open(offset - step) }) { Text(stringResource(R.string.previous_page)) }
            if (more) TextButton(onClick = { open(offset + step) }) { Text(stringResource(R.string.next_page)) }
        }
    }
}

@Composable
private fun ServingSwitch(enabled: Boolean, sharing: DriveSharing, ask: (SharePrompt) -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(R.string.drive_publish), Modifier.weight(1f), style = MaterialTheme.typography.titleMedium)
        Switch(checked = enabled, onCheckedChange = { if (it) ask(SharePrompt.Enable) else sharing.serving(false) })
    }
    Text(stringResource(R.string.drive_publish_info), style = MaterialTheme.typography.bodySmall)
}

private fun LazyListScope.accessDetails(
    pane: DrivePane.Details, serving: Boolean, account: String?, sharing: DriveSharing, ask: (SharePrompt) -> Unit,
) {
    item {
        ServingSwitch(serving, sharing, ask)
        Button(onClick = { sharing.readers(pane) }) { Text(stringResource(R.string.drive_grant)) }
        Text(stringResource(R.string.drive_access), style = MaterialTheme.typography.titleMedium)
        if (pane.page.entries.isEmpty()) Text(stringResource(R.string.drive_empty))
    }
    items(pane.page.entries) { grant ->
        ListItem(headlineContent = { Text(audienceName(grant.target, account)) }, supportingContent = {
            Text(when {
                grant.permanent -> stringResource(R.string.drive_until)
                grant.expires == null -> stringResource(R.string.drive_replica)
                else -> DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(checkNotNull(grant.expires)))
            })
        }, trailingContent = {
            if (grant.expires != null && !grant.target.startsWith("used:")) {
                TextButton(onClick = { ask(SharePrompt.Revoke(grant)) }) { Text(stringResource(R.string.drive_revoke)) }
            }
        })
    }
    pages(pane.offset, 50u, pane.page.more) { sharing.details(pane.file, it, pane.published) }
    if (pane.page.entries.isNotEmpty()) item {
        TextButton(onClick = { ask(SharePrompt.Revoke(null)) }) { Text(stringResource(R.string.drive_revoke_all)) }
    }
}

@Composable
private fun audienceName(target: String, account: String?): String = when (target) {
    "public:lan" -> stringResource(R.string.drive_public_lan)
    "public:reachable" -> stringResource(R.string.drive_public_reachable)
    account -> stringResource(R.string.drive_own_devices)
    else -> target
}

private fun LazyListScope.audiences(
    pane: DrivePane.Readers, account: String?, sharing: DriveSharing, ask: (SharePrompt) -> Unit,
) {
    item {
        Text(pane.details.file.name, style = MaterialTheme.typography.titleMedium)
        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            FilterChip(selected = !pane.groups, onClick = { sharing.readers(pane.details) },
                label = { Text(stringResource(R.string.drive_accounts)) })
            FilterChip(selected = pane.groups, onClick = { sharing.readers(pane.details, true) },
                label = { Text(stringResource(R.string.groups)) })
        }
        if (!pane.groups && pane.cursor == null && account != null) {
            val own = DriveAudience(account, stringResource(R.string.drive_own_devices))
            TextButton(onClick = { ask(SharePrompt.Grant(own)) }) { Text(own.name) }
        }
    }
    items(pane.targets) { target ->
        ListItem(modifier = Modifier.clickable { ask(SharePrompt.Grant(target)) },
            headlineContent = { Text(target.name) }, supportingContent = { Text(target.id.take(12)) })
    }
    item {
        if (pane.cursor != null) TextButton(onClick = { sharing.readers(pane.details, pane.groups) }) {
            Text(stringResource(R.string.drive_first))
        }
        pane.next?.let { next ->
            TextButton(onClick = { sharing.readers(pane.details, pane.groups, next) }) { Text(stringResource(R.string.next_page)) }
        }
    }
    if (!pane.groups && pane.cursor == null) item {
        Text(stringResource(R.string.drive_public_warning), style = MaterialTheme.typography.bodySmall)
        for (scope in listOf("public:lan", "public:reachable")) {
            val target = DriveAudience(scope, audienceName(scope, account))
            TextButton(onClick = { ask(SharePrompt.Grant(target)) }) { Text(target.name) }
        }
    }
}

@Composable
private fun ShareConfirmation(
    prompt: SharePrompt, pane: DrivePane, account: String?, sharing: DriveSharing, dismiss: () -> Unit,
) {
    var days by remember(prompt) { mutableIntStateOf(7) }
    val title = when (prompt) {
        SharePrompt.Enable -> R.string.drive_publish
        is SharePrompt.Grant -> R.string.drive_grant
        is SharePrompt.Revoke -> if (prompt.grant == null) R.string.drive_revoke_all else R.string.drive_revoke
        is SharePrompt.Save -> R.string.drive_save
    }
    AlertDialog(onDismissRequest = dismiss, title = { Text(stringResource(title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                when (prompt) {
                    SharePrompt.Enable -> Text(stringResource(R.string.drive_publish_info))
                    is SharePrompt.Grant -> {
                        Text((pane as DrivePane.Readers).details.file.name)
                        Text(prompt.target.name, style = MaterialTheme.typography.titleMedium)
                        if (prompt.target.id.startsWith("public:")) {
                            Text(stringResource(R.string.drive_public_warning), color = MaterialTheme.colorScheme.error)
                        } else Text(prompt.target.id)
                        Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                            for (choice in listOf(1, 7, 30, 90, 365, 0)) {
                                FilterChip(choice == days, { days = choice }, label = {
                                    Text(when (choice) {
                                        0 -> stringResource(R.string.drive_until)
                                        1 -> stringResource(R.string.drive_day)
                                        else -> stringResource(R.string.drive_days, choice)
                                    })
                                })
                            }
                        }
                        Text(stringResource(R.string.drive_copy_notice))
                    }
                    is SharePrompt.Revoke -> {
                        Text((pane as DrivePane.Details).file.name)
                        prompt.grant?.let { Text(audienceName(it.target, account)) }
                        Text(stringResource(R.string.drive_copy_notice))
                    }
                    is SharePrompt.Save -> {
                        Text(prompt.file.name)
                        Text(Formatter.formatFileSize(LocalContext.current, prompt.file.size.toLong()))
                        Text(stringResource(R.string.drive_save_info))
                    }
                }
            }
        },
        confirmButton = {
            TextButton(onClick = {
                dismiss()
                when (prompt) {
                    SharePrompt.Enable -> sharing.serving(true)
                    is SharePrompt.Grant -> sharing.grant((pane as DrivePane.Readers).details.file, prompt.target.id, days)
                    is SharePrompt.Revoke -> sharing.revoke((pane as DrivePane.Details).file, prompt.grant)
                    is SharePrompt.Save -> (pane as DrivePane.Remote).let { sharing.remote(it.peer, it.offset, prompt.file) }
                }
            }) { Text(stringResource(title)) }
        },
        dismissButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.cancel)) } })
}
