package org.octopusgarage.meshtalk

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.ForwardOutcome
import uniffi.mesh_talk_mobile.Message

@Composable
internal fun ForwardFilePicker(target: AttachmentTarget, controller: ForwardController, close: () -> Unit) {
    var plan by remember(target) { mutableStateOf<ForwardPlan?>(null) }
    val current = plan
    if (current == null) {
        RecipientPicker(controller, close) {
            plan = ForwardPlan(target.conversation, null, setOf(checkNotNull(target.message)), it)
        }
    } else {
        ForwardConfirmation(current, emptyList(), controller, close, checkNotNull(target.card).name)
    }
}

@Composable
internal fun ForwardPicker(
    initial: String, source: String, rows: List<Message>, controller: ForwardController, close: () -> Unit,
) {
    var selected by remember(initial, source) { mutableStateOf(emptySet<String>()) }
    var plan by remember(initial, source) { mutableStateOf<ForwardPlan?>(null) }
    var anchor by remember(initial, source) { mutableStateOf<String?>(null) }
    val current = plan
    when {
        selected.isEmpty() -> MessagePicker(initial, rows, close, R.string.forward_messages, R.string.forward_choose) {
            selected = it
            // Keep the selected slice accessible even when forwarding to
            // this same chat moves the original rows off the latest page.
            anchor = rows.getOrNull(rows.size / 2)?.id
        }
        current == null -> RecipientPicker(controller, close) {
            plan = ForwardPlan(source, anchor, selected, it)
        }
        else -> ForwardConfirmation(current, rows, controller, close)
    }
}

@Composable
private fun RecipientLabel(person: ForwardRecipient, full: Boolean) {
    Text(if (person.self) stringResource(R.string.message_self) else person.name,
        maxLines = 2, overflow = TextOverflow.Ellipsis)
    Text(if (full) person.id.chunked(16).joinToString("\n") else person.id.take(16),
        fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall,
        color = LocalMeshColors.current.muted_foreground)
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun RecipientPicker(
    controller: ForwardController, close: () -> Unit, title: Int = R.string.forward_to,
    select: (ForwardRecipient) -> Unit,
) {
    var cursor by remember { mutableStateOf(ForwardCursor()) }
    var page by remember(cursor) { mutableStateOf<ForwardPage?>(null) }
    var failed by remember(cursor) { mutableStateOf(false) }
    var turn by remember { mutableIntStateOf(0) }
    LaunchedEffect(cursor, turn) {
        failed = false
        page = controller.candidates(cursor)
        failed = page == null
    }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(title)) },
        text = {
            Column {
                PrimaryTabRow(selectedTabIndex = cursor.list.ordinal) {
                    ForwardList.entries.forEach { list ->
                        Tab(selected = cursor.list == list, onClick = { cursor = cursor.select(list) },
                            text = { Text(stringResource(list.label)) })
                    }
                }
                val shown = page
                when {
                    failed -> TextButton(onClick = { turn++ }) { Text(stringResource(R.string.retry_send)) }
                    shown == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    else -> {
                        if (shown.items.isEmpty()) {
                            Text(stringResource(R.string.search_empty), modifier = Modifier.padding(vertical = 16.dp))
                        }
                        key(cursor) {
                            LazyColumn(Modifier.fillMaxWidth().weight(1f, fill = false).heightIn(max = 320.dp)) {
                                items(shown.items, key = { it.id }) { person ->
                                    Column(Modifier.fillMaxWidth().clickable { select(person) }.padding(vertical = 12.dp)) {
                                        RecipientLabel(person, false)
                                    }
                                }
                            }
                        }
                        if (cursor.after != null || shown.next != null) {
                            PageButtons(cursor.after != null, shown.next != null, { cursor = cursor.back() },
                                { shown.next?.let { cursor = cursor.next(it) } })
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = close) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
private fun ForwardConfirmation(
    initial: ForwardPlan, rows: List<Message>, controller: ForwardController, close: () -> Unit,
    attachmentName: String? = null,
) {
    val scope = rememberCoroutineScope()
    var plan by remember(initial) { mutableStateOf(initial) }
    var busy by remember { mutableStateOf(false) }
    var attempted by remember { mutableStateOf(false) }
    var result by remember { mutableStateOf<ForwardOutcome?>(null) }
    val complete = plan.finished(result)
    val valid = attachmentName != null || plan.canSubmit(rows.filterNot { it.unavailable }.map { it.id }.toSet())
    AlertDialog(
        onDismissRequest = { if (!busy) close() },
        title = { Text(stringResource(R.string.forward_to)) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                RecipientLabel(plan.recipient, true)
                attachmentName?.let { Text(stringResource(R.string.file_card, it)) }
                if (plan.ids.size > 1 && rows.none { it.id in plan.ids && it.expiresInMs != null }) {
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .toggleable(plan.merged, enabled = !busy && !attempted, role = Role.Checkbox) {
                            plan = plan.chooseMerged(it)
                        }, verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(plan.merged, onCheckedChange = null, enabled = !busy && !attempted)
                        Text(stringResource(R.string.forward_merge), Modifier.padding(start = 10.dp))
                    }
                }
                Text(stringResource(if (plan.merged) R.string.forward_merged_confirm
                    else R.string.forward_confirm, plan.ids.size))
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                result?.let {
                    Text(stringResource(R.string.forward_counts, it.accepted.toInt(), it.pending.toInt(), it.failed.toInt()))
                }
                if (!busy && !complete && (!valid || attempted && result == null)) {
                    Text(stringResource(if (!valid) R.string.favorite_selection_changed else R.string.forward_uncertain),
                        color = LocalMeshColors.current.destructive)
                }
            }
        },
        confirmButton = {
            if (complete) {
                TextButton(onClick = close) { Text(stringResource(R.string.close)) }
            } else TextButton(enabled = valid && !busy, onClick = {
                if (busy) return@TextButton
                busy = true
                scope.launch {
                    try {
                        attempted = true
                        val ready = controller.prepare(plan)
                        if (ready != null) {
                            plan = ready
                            result = controller.submit(checkNotNull(ready.request), attachmentName != null)
                        }
                    } finally {
                        busy = false
                    }
                }
            }) { Text(stringResource(if (attempted) R.string.retry_send else R.string.forward_messages)) }
        },
        dismissButton = {
            if (!complete) TextButton(enabled = !busy, onClick = close) {
                Text(stringResource(if (attempted) R.string.close else R.string.cancel))
            }
        },
    )
}
