package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import uniffi.mesh_talk_mobile.ForwardedRecord
import uniffi.mesh_talk_mobile.Message

@Composable
internal fun ForwardedViewer(
    source: String, id: String, row: Message?, forwarding: ForwardController, close: () -> Unit,
) {
    if (row == null || row.recalled || row.forwardedCount == 0u) {
        LaunchedEffect(source, id) { close() }
        return
    }
    var offsets by remember(source, id) { mutableStateOf(listOf(0)) }
    val offset = offsets.last()
    key(source, id, offset) {
        var page by remember { mutableStateOf<ForwardedRecord?>(null) }
        var loading by remember { mutableStateOf(true) }
        LaunchedEffect(Unit) {
            page = forwarding.record(source, id, offset)
            loading = false
        }
        val value = page
        val time = remember { DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT) }
        AlertDialog(
            onDismissRequest = close,
            title = {
                Text(stringResource(R.string.forward_record, row.forwardedCount.toInt()))
            },
            text = {
                when {
                    loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    value == null -> Text(stringResource(R.string.message_unavailable))
                    else -> LazyColumn(Modifier.fillMaxWidth().heightIn(max = 420.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp)) {
                        if (value.title.isNotBlank()) item {
                            Text(value.title, maxLines = 2, overflow = TextOverflow.Ellipsis,
                                style = MaterialTheme.typography.titleMedium)
                        }
                        items(value.lines) { line ->
                            Column {
                                Text(line.sender, style = MaterialTheme.typography.labelLarge,
                                    maxLines = 2, overflow = TextOverflow.Ellipsis)
                                Text(time.format(Date(line.sentAtMs.toLong())),
                                    style = MaterialTheme.typography.bodySmall)
                                Text(line.text ?: stringResource(R.string.message_unavailable))
                            }
                        }
                    }
                }
            },
            confirmButton = { TextButton(onClick = close) { Text(stringResource(R.string.close)) } },
            dismissButton = {
                if (offset > 0) TextButton(onClick = { offsets = offsets.dropLast(1) }) {
                    Text(stringResource(R.string.previous_page))
                }
                if (value != null && offset + value.lines.size < value.total.toInt()) {
                    TextButton(onClick = { offsets = offsets + (offset + value.lines.size) }) {
                        Text(stringResource(R.string.next_page))
                    }
                }
            },
        )
    }
}
