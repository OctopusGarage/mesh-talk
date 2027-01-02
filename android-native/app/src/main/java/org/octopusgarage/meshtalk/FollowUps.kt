package org.octopusgarage.meshtalk

import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.FollowUpPage
import uniffi.mesh_talk_mobile.FollowUpRef

private const val UNDO_MS = 5_000L

internal class FollowUpController(private val access: MessageAccess) {
    var invalidate: (() -> Unit)? = null
    suspend fun load(offset: UInt) = access(false) { it.followUps(offset) }
    suspend fun resolve(reference: FollowUpRef) = access(false) { it.followUpTarget(reference) }
    suspend fun status(reference: FollowUpRef) = access(false) { it.followUpStatus(reference) }
    suspend fun set(reference: FollowUpRef, flagged: Boolean) =
        access(false) { it.setFollowUp(reference, flagged) } != null
}

@Composable
internal fun FollowUpAction(
    controller: FollowUpController, reference: FollowUpRef, enabled: Boolean, dismiss: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var current by remember(reference) { mutableStateOf<Boolean?>(null) }
    var busy by remember(reference) { mutableStateOf(true) }
    var failed by remember(reference) { mutableStateOf(false) }
    var undo by remember(reference) { mutableStateOf(false) }
    suspend fun load() {
        current = controller.status(reference)
        failed = current == null
        busy = false
    }
    LaunchedEffect(reference) { load() }
    LaunchedEffect(undo) { if (undo) { delay(UNDO_MS); dismiss() } }
    val label = when {
        failed -> R.string.follow_failed
        undo -> R.string.follow_undo
        current == true -> R.string.follow_done
        else -> R.string.follow_add
    }
    DropdownMenuItem(text = { Text(stringResource(label)) }, enabled = enabled && !busy, onClick = {
        if (busy) return@DropdownMenuItem
        busy = true
        scope.launch {
            if (failed) {
                load()
                return@launch
            }
            val next = current != true
            if (controller.set(reference, next)) {
                current = next
                if (next) dismiss() else undo = true
            } else {
                failed = true
                undo = false
            }
            busy = false
        }
    })
}

@Composable
internal fun FollowUpScreen(phone: PhoneModel, own: String, back: () -> Unit) {
    BackHandler(onBack = back)
    val controller = phone.followUps
    val scope = rememberCoroutineScope()
    var page by remember { mutableStateOf<FollowUpPage?>(null) }
    var offset by remember { mutableStateOf(0u) }
    var loading by remember { mutableStateOf(true) }
    var saving by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    var undo by remember { mutableStateOf<FollowUpRef?>(null) }
    var closeWhenEmpty by remember { mutableStateOf(false) }
    val requests = remember { Channel<Unit>(Channel.CONFLATED) }
    var generation by remember { mutableLongStateOf(0L) }
    fun refresh() {
        generation++
        page = null
        loading = true
        requests.trySend(Unit)
    }
    DisposableEffect(controller) {
        controller.invalidate = ::refresh
        onDispose {
            controller.invalidate = null
            requests.close()
        }
    }
    var sampledAt by remember { mutableLongStateOf(0L) }
    LaunchedEffect(offset) {
        refresh()
        for (ignored in requests) {
            val start = SystemClock.elapsedRealtime()
            val generationAtStart = generation
            val result = controller.load(offset)
            if (generation != generationAtStart) continue
            if (result != null && result.items.isEmpty() && offset > 0u) {
                offset -= 20u
                return@LaunchedEffect
            }
            sampledAt = start
            page = result
            loading = false
        }
    }
    LaunchedEffect(page, sampledAt) {
        val remaining = page?.refreshAfterMs ?: return@LaunchedEffect
        val elapsed = SystemClock.elapsedRealtime() - sampledAt
        delay((remaining.coerceAtMost(Long.MAX_VALUE.toULong()).toLong() - elapsed).coerceAtLeast(0L))
        refresh()
    }
    LaunchedEffect(undo) {
        if (undo != null) {
            delay(UNDO_MS)
            undo = null
        }
    }
    LaunchedEffect(page, undo, saving, closeWhenEmpty) {
        if (closeWhenEmpty && page?.items?.isEmpty() == true && undo == null && !saving) back()
    }
    fun change(reference: FollowUpRef, restore: Boolean) {
        if (saving) return
        saving = true
        scope.launch {
            failed = !controller.set(reference, restore)
            if (!failed) {
                undo = reference.takeUnless { restore }
                closeWhenEmpty = !restore
                refresh()
            } else closeWhenEmpty = false
            saving = false
        }
    }
    val current = page
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back_chats))
            }
            Text(stringResource(R.string.follow_title), style = MaterialTheme.typography.titleLarge)
        }
        Text(stringResource(R.string.follow_privacy), modifier = Modifier.padding(horizontal = 16.dp),
            style = MaterialTheme.typography.bodySmall)
        if (loading || saving) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (failed || !loading && current == null) {
            TextButton(onClick = { failed = false; refresh() }) { Text(stringResource(R.string.follow_failed)) }
        }
        undo?.let { ref ->
            TextButton(onClick = { change(ref, true) }, enabled = !saving) { Text(stringResource(R.string.follow_undo)) }
        }
        if (current != null && current.items.isEmpty()) {
            Text(stringResource(R.string.follow_empty), Modifier.padding(16.dp))
        }
        key(offset) {
            LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                items(current?.items.orEmpty(), key = { it.reference.target + it.reference.messageId }) { item ->
                    val ref = item.reference
                    Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        val title = when {
                            item.preview == null -> stringResource(R.string.message_unavailable)
                            ref.target == own -> stringResource(R.string.message_self)
                            else -> item.title.ifBlank { ref.target.take(10) }
                        }
                        TextButton(modifier = Modifier.weight(1f), enabled = item.preview != null && !saving,
                            onClick = {
                                if (saving || page !== current) return@TextButton
                                saving = true
                                scope.launch {
                                    val target = controller.resolve(ref)
                                    if (target == null) {
                                        failed = true
                                        saving = false
                                        refresh()
                                    } else {
                                        back()
                                        val person = target.person
                                        if (person != null) phone.open(person, followUp = ref.messageId)
                                        else phone.groups.openFollowUp(ref.target, ref.messageId)
                                    }
                                }
                            }) {
                            Column(Modifier.fillMaxWidth()) {
                                Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                item.preview?.let {
                                    val line = when {
                                        item.attachment -> stringResource(R.string.file_card, it)
                                        it.isBlank() -> stringResource(R.string.jump_to_message)
                                        else -> it
                                    }
                                    Text(line, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                        color = LocalMeshColors.current.foreground)
                                }
                            }
                        }
                        TextButton(enabled = !saving, onClick = { change(ref, false) }) {
                            Text(stringResource(R.string.follow_done))
                        }
                    }
                    HorizontalDivider()
                }
            }
        }
        if (offset != 0u || current?.more == true) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(enabled = offset > 0u && !saving && !loading, onClick = { offset -= 20u }) {
                    Text(stringResource(R.string.previous_page))
                }
                TextButton(enabled = current?.more == true && !saving && !loading, onClick = { offset += 20u }) {
                    Text(stringResource(R.string.next_page))
                }
            }
        }
    }
}
