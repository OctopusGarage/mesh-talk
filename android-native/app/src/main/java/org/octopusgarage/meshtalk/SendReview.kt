package org.octopusgarage.meshtalk

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.PendingSend

@Composable
internal fun SendReview(pending: PendingSend, busy: Boolean, resolve: (PendingSend, Boolean) -> Unit) {
    val colors = LocalMeshColors.current
    val expired = deadlinePassed(pending.requestId, pending.expiresAtMs) || (pending.needsReview && pending.expiresAtMs != null)
    val reviewOnly = expired || pending.needsReview
    var inspect by remember(pending.requestId) { mutableStateOf(false) }
    val title = stringResource(if (busy) R.string.sending_local else R.string.send_unconfirmed)
    Surface(color = colors.card) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f).clickable(enabled = !busy) { inspect = true }.padding(vertical = 6.dp)) {
                Text(title, style = MaterialTheme.typography.labelMedium, color = colors.primary)
                Text(if (expired) stringResource(R.string.timer_expired) else pending.text,
                    maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
            }
            if (!busy) TextButton(onClick = { inspect = true }) { Text(stringResource(R.string.review_send)) }
        }
    }
    if (inspect) AlertDialog(
        onDismissRequest = { inspect = false },
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(stringResource(if (reviewOnly) R.string.send_too_old else R.string.retry_same_send))
                Spacer(Modifier.height(12.dp))
                when {
                    expired -> Text(stringResource(R.string.timer_expired))
                    pending.expiresAtMs != null -> {
                        Text(stringResource(R.string.timer_frozen))
                        Text(pending.text)
                    }
                    else -> SelectionContainer { Text(pending.text) }
                }
            }
        },
        dismissButton = {
            TextButton(onClick = { inspect = false; resolve(pending, true) }) {
                Text(stringResource(R.string.discard), color = colors.destructive)
            }
        },
        confirmButton = {
            if (reviewOnly) {
                TextButton(onClick = { inspect = false }) { Text(stringResource(R.string.close)) }
            } else {
                Button(onClick = { inspect = false; resolve(pending, false) }) { Text(stringResource(R.string.retry_send)) }
            }
        },
    )
}
