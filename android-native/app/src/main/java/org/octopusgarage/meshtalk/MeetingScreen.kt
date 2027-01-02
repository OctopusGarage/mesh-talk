package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp

internal fun MeetingMode.label() = when (this) {
    MeetingMode.Automatic -> R.string.meeting_auto
    MeetingMode.Four -> R.string.meeting_four
    MeetingMode.Eight -> R.string.meeting_eight
}

@Composable
internal fun MeetingScreen(room: MeetingView, meetings: GroupMeetings) {
    BackHandler { meetings.leave() }
    if (room.phase == CallPhase.Permission) {
        MediaPermission(room, video = false) { meetings.permission(room, it) }
    }
    var removing by remember { mutableStateOf<MeetingPerson?>(null) }
    removing?.takeIf { it in room.people }?.let { peer ->
        AlertDialog(onDismissRequest = { removing = null },
            title = { Text(stringResource(R.string.meeting_remove)) },
            text = { Text(peer.name) },
            confirmButton = { TextButton(onClick = { removing = null; meetings.remove(peer) }) {
                Text(stringResource(R.string.meeting_remove))
            } },
            dismissButton = { TextButton(onClick = { removing = null }) { Text(stringResource(R.string.cancel)) } })
    }
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(20.dp),
        horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        Text(stringResource(if (room.mode == MeetingMode.Automatic) R.string.meeting_title else room.mode.label()), color = MaterialTheme.colorScheme.primary)
        Text(room.name, style = MaterialTheme.typography.headlineSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
        val state = when (room.phase) {
            CallPhase.Calling -> R.string.meeting_wait
            CallPhase.Live -> R.string.call_live
            CallPhase.Ended -> room.message ?: R.string.call_ended
            else -> R.string.call_connecting
        }
        Text(stringResource(state), style = MaterialTheme.typography.titleMedium)
        if (room.phase == CallPhase.Ended) {
            Button(onClick = { meetings.leave() }) { Text(stringResource(R.string.close)) }
            return@Column
        }
        room.message?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        for (peer in room.people) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(peer.name, maxLines = 2, overflow = TextOverflow.Ellipsis)
                    Text(stringResource(if (peer.connected) R.string.call_live else R.string.call_connecting),
                        style = MaterialTheme.typography.bodySmall)
                }
                if (room.host) TextButton(onClick = { removing = peer }) { Text(stringResource(R.string.meeting_remove)) }
            }
        }
        if (room.phase in setOf(CallPhase.Calling, CallPhase.Connecting, CallPhase.Live)) {
            OutlinedButton(onClick = meetings::toggleMute) {
                Text(stringResource(if (room.muted) R.string.call_unmute else R.string.call_mute))
            }
            if (room.routes != null) AudioOutputPicker(room.routes, meetings::chooseOutput)
            else OutlinedButton(onClick = meetings::toggleSpeaker) {
                Text(stringResource(if (room.speaker) R.string.call_auto_audio else R.string.call_speaker))
            }
        }
        Button(onClick = { meetings.leave() }, modifier = Modifier.fillMaxWidth()) {
            Text(stringResource(R.string.meeting_leave))
        }
        if (room.host && room.people.isNotEmpty()) TextButton(onClick = { meetings.leave(everyone = true) }) {
            Text(stringResource(R.string.meeting_end), color = MaterialTheme.colorScheme.error)
        }
    }
}
