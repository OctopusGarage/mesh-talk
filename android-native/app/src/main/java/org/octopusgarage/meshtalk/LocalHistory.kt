package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

// Keep identifiers only. A new unlock, navigation or a later message
// requires a new confirmation. Core checks the tail again on its queue.
internal data class ClearRequest(
    val generation: Long, val target: String, val revision: ULong, val latestId: String,
)

internal fun Timeline.clearRequest(generation: Long, target: String): ClearRequest? {
    val page = window ?: return null
    if (busy || page.newer || page.missing) return null
    val end = page.messages.lastOrNull() ?: return null
    return ClearRequest(generation, target, page.historyRevision, end.id)
}

internal class LocalHistory(
    private val access: MessageAccess,
    val selection: (String) -> ClearRequest?,
    private val invalidate: (String) -> Unit,
) {
    suspend fun clear(request: ClearRequest): Boolean {
        if (selection(request.target) != request) return false
        // A failure can follow durable suppression. Discard the old projection
        // before the write. MessageAccess will issue a refresh in either case.
        invalidate(request.target)
        return access(true) { it.clearLocalHistory(request.target, request.revision, request.latestId) } != null
    }
}

@Composable
internal fun ClearHistoryDialog(
    history: LocalHistory,
    request: ClearRequest,
    current: ClearRequest?,
    label: String,
    close: () -> Unit,
) {
    val actions = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val stale = !busy && request != current
    val cancel = { if (!busy) close() }
    AlertDialog(
        onDismissRequest = cancel,
        title = { Text(stringResource(R.string.history_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                IdentityText(label, request.target)
                Text(stringResource(R.string.history_detail))
                when {
                    busy -> LinearProgressIndicator()
                    failed -> Text(stringResource(R.string.erase_failed), color = LocalMeshColors.current.destructive)
                    stale -> Text(stringResource(R.string.history_changed), color = LocalMeshColors.current.destructive)
                }
            }
        },
        confirmButton = {
            TextButton(enabled = !busy && !failed && !stale, onClick = {
                if (!busy) {
                    busy = true
                    actions.launch {
                        failed = !history.clear(request)
                        busy = false
                        if (!failed) close()
                    }
                }
            }) {
                Text(stringResource(R.string.history_confirm), color = LocalMeshColors.current.destructive)
            }
        },
        dismissButton = {
            TextButton(onClick = cancel, enabled = !busy) {
                Text(stringResource(if (failed || stale) R.string.close else R.string.cancel))
            }
        },
    )
}
