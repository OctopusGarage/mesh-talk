package org.octopusgarage.meshtalk

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.runtime.*
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.Message

internal fun Message.copyable() = !unavailable && !recalled && protection == null && expiresInMs == null &&
    attachment == null && forwardedCount == 0u && text.isNotEmpty()

internal fun privateClip(label: String, text: String): ClipData = ClipData.newPlainText(label, text).apply {
    description.extras = PersistableBundle().apply {
        putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true)
    }
}

internal class MessageClipboard(
    private val context: Context,
    private val access: MessageAccess,
    private val current: (String) -> Timeline?,
) {
    suspend fun copy(source: String, anchor: String?, ids: Set<String>): Boolean {
        fun eligible(): Boolean {
            val page = current(source) ?: return false
            if (page.anchor != anchor || page.busy) return false
            return canSaveSelection(ids, page.messages.filter { it.copyable() }.map { it.id }.toSet())
        }
        if (!eligible()) return false
        // Re-read on the session dispatcher. No bodies in picker state or
        // saved state, and no clipboard access before explicit confirmation.
        val text = access(false) { clipboardText(it.copyMessages(source, anchor, ids.toList())) } ?: return false
        if (!eligible()) return false
        return try {
            val clipboard = context.getSystemService(ClipboardManager::class.java) ?: return false
            clipboard.setPrimaryClip(privateClip(context.getString(R.string.app_name), text))
            true
        } catch (_: RuntimeException) {
            false
        }
    }
}

@Composable
internal fun CopyPicker(
    initial: String, source: String, page: Timeline, rows: List<Message>,
    clipboard: MessageClipboard, close: () -> Unit, report: (Int?) -> Unit,
) {
    // Dismissing the dialog or leaving the chat cancels the pending handoff.
    val scope = rememberCoroutineScope()
    var pending by remember { mutableStateOf(false) }
    MessagePicker(initial, rows.filter { it.copyable() }, close, R.string.copy_messages, R.string.copy_selected,
        detail = R.string.copy_detail, busy = pending) { ids ->
        if (!pending) {
            pending = true
            scope.launch {
                val ok = clipboard.copy(source, page.anchor, ids)
                report(when {
                    !ok -> R.string.copy_failed
                    Build.VERSION.SDK_INT < 33 -> R.string.copy_done
                    else -> null
                })
                close()
            }
        }
    }
}
