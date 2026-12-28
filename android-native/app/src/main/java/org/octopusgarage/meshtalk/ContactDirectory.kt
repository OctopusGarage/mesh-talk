package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.ContactChange
import uniffi.mesh_talk_mobile.ContactReview
import uniffi.mesh_talk_mobile.ManagedContact
import uniffi.mesh_talk_mobile.ManagedContacts

internal data class ContactSelection(val generation: Long, val review: ContactReview)
internal data class ContactDecision(val selection: ContactSelection, val delete: Boolean)

internal fun Timeline.contactSelection(generation: Long, owner: String, device: String, id: String): ContactSelection? {
    val page = window ?: return null
    if (id == owner || busy || missing || page.newer || page.missing) return null
    return ContactSelection(generation, ContactReview(owner, device, id, page.historyRevision, page.messages.lastOrNull()?.id))
}

internal class ContactDirectory(
    private val access: MessageAccess,
    private val active: () -> Boolean,
    private val selection: (String) -> ContactSelection?,
) {
    fun review(id: String) = if (active()) selection(id) else null

    suspend fun change(decision: ContactDecision, clear: Boolean): Boolean {
        val request = decision.selection
        if (review(request.review.accountId) != request) return false
        val action = when {
            !decision.delete -> ContactChange.HIDE
            clear -> ContactChange.DELETE_AND_CLEAR
            else -> ContactChange.DELETE
        }
        return access(true) { it.changeContact(request.review, action) } != null
    }

    suspend fun page(deleted: Boolean, first: UInt) = if (active()) access(false) {
        it.managedContacts(deleted, first)
    } else null

    suspend fun restore(row: ManagedContact) = active() && access(true) { it.restoreContact(row) } != null
}

@Composable
internal fun ChangeContactDialog(
    directory: ContactDirectory,
    name: String,
    decision: ContactDecision,
    current: ContactSelection?,
    close: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var clear by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val stale = !busy && current != decision.selection
    val title = if (decision.delete) R.string.contact_delete else R.string.contact_hide
    AlertDialog(
        onDismissRequest = { if (!busy) close() },
        title = { Text(stringResource(title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                IdentityText(name, decision.selection.review.accountId)
                Text(stringResource(if (decision.delete) R.string.contact_delete_scope else R.string.contact_hide_scope))
                if (decision.delete) {
                    ChoiceRow(stringResource(R.string.contact_delete_history), clear, !busy && !failed && !stale) {
                        clear = it
                    }
                    if (clear) Text(stringResource(R.string.contact_delete_warning), color = LocalMeshColors.current.destructive)
                }
                if (busy) LinearProgressIndicator()
                if (stale || failed) Text(stringResource(R.string.contact_unavailable), color = LocalMeshColors.current.destructive)
            }
        },
        confirmButton = {
            TextButton(enabled = !busy && !stale && !failed, onClick = {
                if (!busy) {
                    busy = true
                    scope.launch {
                        if (directory.change(decision, clear)) close()
                        else { failed = true; busy = false }
                    }
                }
            }) {
                if (decision.delete) Text(stringResource(title), color = LocalMeshColors.current.destructive)
                else Text(stringResource(title))
            }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = close) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
internal fun ManagedContactsDialog(directory: ContactDirectory, close: () -> Unit) {
    val scope = rememberCoroutineScope()
    var deleted by remember { mutableStateOf(false) }
    var first by remember { mutableStateOf(0u) }
    var refresh by remember { mutableIntStateOf(0) }
    var page by remember(deleted, first, refresh) { mutableStateOf<ManagedContacts?>(null) }
    var selected by remember { mutableStateOf<ManagedContact?>(null) }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(directory, deleted, first, refresh) {
        page = directory.page(deleted, first)
        failed = page == null
    }
    val target = selected
    val action = if (deleted) R.string.contact_reopen else R.string.contact_unhide
    val dismiss = {
        if (!busy) {
            if (target == null || failed) close() else selected = null
        }
    }
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(stringResource(if (target == null) R.string.contact_management else action)) },
        text = {
            key(deleted, first, target, refresh) {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (target == null) {
                        ChoiceRow(stringResource(R.string.contact_deleted), deleted, !failed && page != null) {
                            first = 0u
                            deleted = it
                        }
                        Text(stringResource(if (deleted) R.string.contact_reopen_scope else R.string.contact_hide_scope))
                        page?.let { entries ->
                            if (entries.total == 0u) Text(stringResource(R.string.contact_none))
                            else {
                                val start = entries.start.toInt()
                                Text(stringResource(R.string.page_range, start + 1, start + entries.rows.size, entries.total.toInt()))
                                if (entries.previous != null || entries.next != null) Row {
                                    TextButton(enabled = entries.previous != null, onClick = {
                                        entries.previous?.let { first = it }
                                    }) { Text(stringResource(R.string.previous_page)) }
                                    TextButton(enabled = entries.next != null, onClick = {
                                        entries.next?.let { first = it }
                                    }) { Text(stringResource(R.string.next_page)) }
                                }
                                for (row in entries.rows) {
                                    HorizontalDivider()
                                    IdentityText(row.name, row.accountId)
                                    OutlinedButton(onClick = { selected = row }) { Text(stringResource(action)) }
                                }
                            }
                        }
                    } else {
                        IdentityText(target.name, target.accountId)
                        Text(stringResource(if (target.deleted) R.string.contact_reopen_scope else R.string.contact_hide_scope))
                    }
                    if (failed) Text(stringResource(R.string.contact_unavailable), color = LocalMeshColors.current.destructive)
                    else if (busy || page == null) LinearProgressIndicator()
                }
            }
        },
        confirmButton = {
            if (target != null && !failed) TextButton(enabled = !busy, onClick = {
                if (!busy) {
                    busy = true
                    scope.launch {
                        if (directory.restore(target)) {
                            selected = null
                            refresh++
                        } else failed = true
                        busy = false
                    }
                }
            }) { Text(stringResource(action)) }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = dismiss) {
                Text(stringResource(if (target == null || failed) R.string.close else R.string.cancel))
            }
        },
    )
}
