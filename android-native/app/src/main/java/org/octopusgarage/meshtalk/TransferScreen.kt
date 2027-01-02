package org.octopusgarage.meshtalk

import android.os.SystemClock
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.FileConsent
import uniffi.mesh_talk_mobile.TransferItem

@Composable
internal fun TransferScreen(browser: TransferBrowser, position: TransferPosition, own: String) {
    var request by remember { mutableIntStateOf(0) }
    var loading by remember { mutableStateOf(true) }
    var selecting by remember { mutableStateOf(false) }
    var stale by remember { mutableStateOf(false) }
    var result by remember { mutableStateOf<TransferResult?>(null) }
    val scope = rememberCoroutineScope()

    LaunchedEffect(request) {
        loading = true
        stale = false
        result = null
        val snapshot = browser.read(position)
        val lifetime = snapshot?.lifetime
        loading = false
        if (lifetime == null) {
            result = snapshot
        } else {
            // Include time spent reading other conversations in the deadline.
            // A slow or missed reload must not extend local retention.
            val left = lifetime - (SystemClock.elapsedRealtime() - snapshot.sampledAt)
            if (left > 0L) {
                result = snapshot
                delay(left)
            }
            result = null
        }
    }
    AccountScreen(stringResource(R.string.transfers), browser::close) {
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (browser.hasPrevious) {
                TextButton(onClick = browser::back) { Text(stringResource(R.string.previous_page)) }
            }
            TextButton(onClick = { request++ }, enabled = !loading && !selecting) {
                Text(stringResource(R.string.transfer_refresh))
            }
        }
        if (loading || selecting) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (stale || (!loading && result == null)) {
            Text(stringResource(R.string.file_unavailable), color = MaterialTheme.colorScheme.error)
        }
        val snapshot = result ?: return@AccountScreen
        if (snapshot.sections.isEmpty()) Text(stringResource(R.string.transfer_empty))
        for ((source, page) in snapshot.sections) {
            if (page == null) {
                Text(stringResource(R.string.file_unavailable))
                continue
            }
            val label = when {
                source.id == own -> stringResource(R.string.message_self)
                source.group -> stringResource(R.string.groups) + " · " + source.name
                else -> source.name
            }
            HorizontalDivider()
            Text(label, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
            if (page.items.isEmpty()) Text(stringResource(R.string.transfer_empty))
            for (item in page.items) {
                Column(Modifier.fillMaxWidth().clickable(enabled = !selecting) {
                    if (!selecting) {
                        selecting = true
                        scope.launch {
                            stale = !browser.select(position, source, label, item.id)
                            selecting = false
                        }
                    }
                }.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(item.card.name, maxLines = 2, overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.titleSmall)
                    Text(localDateTime(item.sentAtMs.toLong()) + " · " +
                        stringResource(R.string.file_bytes, item.card.size.toLong()),
                        style = MaterialTheme.typography.bodySmall, color = LocalMeshColors.current.muted_foreground)
                    Text(transferSummary(item), style = MaterialTheme.typography.bodyMedium)
                }
            }
            if (position is TransferPosition.Recent) page.before?.let { before ->
                TextButton(onClick = { browser.move(position, TransferPosition.Earlier(source, before)) }) {
                    Text(stringResource(R.string.transfer_earlier))
                }
            }
        }
        snapshot.next?.let { next ->
            OutlinedButton(onClick = { browser.move(position, next) }) { Text(stringResource(R.string.next_page)) }
        }
    }
}

@Composable
private fun transferSummary(item: TransferItem): String {
    val sent = item.delivery
    val status = item.status
    return when {
        sent?.delivered == true -> stringResource(R.string.delivered)
        sent?.mixedDevices == true -> stringResource(R.string.transfer_mixed)
        sent?.declined == true -> stringResource(R.string.transfer_refused)
        sent?.waiting == true -> stringResource(R.string.awaiting)
        sent != null -> stringResource(R.string.transfer_acknowledged, sent.done.toLong(), sent.total.toLong())
        status == null -> stringResource(R.string.file_unavailable)
        status.ready -> stringResource(if (item.mine) R.string.transfer_local else R.string.transfer_ready)
        status.consent == FileConsent.PAUSED -> stringResource(R.string.file_paused)
        status.consent == FileConsent.ASK -> stringResource(R.string.transfer_review)
        status.consent == FileConsent.DECLINED -> stringResource(R.string.file_declined)
        else -> stringResource(R.string.file_progress, status.done.toLong(), status.total.toLong())
    }
}
