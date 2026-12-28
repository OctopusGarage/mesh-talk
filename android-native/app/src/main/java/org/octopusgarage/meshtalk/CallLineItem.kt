package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import uniffi.mesh_talk_mobile.CallLine
import uniffi.mesh_talk_mobile.CallResult
import uniffi.mesh_talk_mobile.Message

internal sealed class PersonalRow(val key: String) {
    class Chat(val message: Message) : PersonalRow(message.id)
    class Call(val line: CallLine) : PersonalRow("call:" + line.callId)
}

// Preserve message order and exact IDs. A summary cannot acquire a read
// receipt, a reaction, a reply target or a send action.
internal fun personalRows(messages: List<Message>, calls: List<CallLine>): List<PersonalRow> = buildList {
    var next = 0
    for (message in messages) {
        while (next < calls.size && calls[next].startedMs < message.sentAtMs) {
            add(PersonalRow.Call(calls[next++]))
        }
        add(PersonalRow.Chat(message))
    }
    while (next < calls.size) add(PersonalRow.Call(calls[next++]))
}

@Composable
internal fun CallLineItem(call: CallLine) {
    val time = remember(call.startedMs) {
        DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(call.startedMs.toLong()))
    }
    val kind = stringResource(if (call.video) R.string.call_video else R.string.call_audio)
    val label = stringResource(if (call.outgoing) R.string.call_placed else R.string.call_received, kind)
    val status = stringResource(when (call.result) {
        CallResult.FAILED -> R.string.call_not_connected
        CallResult.INTERRUPTED -> R.string.call_interrupted
        CallResult.COMPLETED -> R.string.call_ended
    })
    val duration = call.seconds?.let { (it / 60u).toString() + ":" + (it % 60u).toString().padStart(2, '0') }
    val colors = LocalMeshColors.current
    Box(Modifier.fillMaxWidth(), contentAlignment = if (call.outgoing) Alignment.CenterEnd else Alignment.CenterStart) {
        Surface(shape = MaterialTheme.shapes.medium, color = colors.muted) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 10.dp)) {
                Text(label, style = MaterialTheme.typography.titleSmall, color = colors.foreground)
                Text(listOfNotNull(status, duration, time).joinToString(" · "),
                    style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
            }
        }
    }
}
