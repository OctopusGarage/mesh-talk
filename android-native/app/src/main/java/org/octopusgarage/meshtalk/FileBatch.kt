package org.octopusgarage.meshtalk

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive

internal const val MAX_DOCUMENTS = 16

internal fun <T> validSelection(items: List<T>, allowed: (T) -> Boolean) =
    items.size in 1..MAX_DOCUMENTS && items.all(allowed) && items.distinct().size == items.size

internal data class DocumentInfo(val name: String, val bytes: Long?) {
    val valid get() = bytes == null || bytes in 1..MAX_ATTACHMENT_BYTES
}

// The controller keeps the provider grants private. A slot is one picker
// entry, even when several providers return the same display name.
internal class FileBatch(val items: List<DocumentInfo>) {
    val valid = items.size in 2..MAX_DOCUMENTS && items.all { it.valid }
    var receipts by mutableStateOf(emptyList<Int>())
        private set
    var pausing by mutableStateOf(false)
        private set
    private var running = false
    val complete get() = receipts.size == items.size

    fun pause() {
        if (running && receipts.size + 1 < items.size) pausing = true
    }

    suspend fun send(deliver: suspend (Int, DocumentInfo) -> Int) {
        if (running || complete || !valid) return
        running = true
        try {
            while (!complete && !pausing) {
                currentCoroutineContext().ensureActive()
                val slot = receipts.size
                val result = try {
                    deliver(slot, items[slot])
                } catch (error: Exception) {
                    if (error is CancellationException) throw error
                    R.string.file_interrupted
                }
                receipts = receipts + result
                // A lost reply may hide a committed operation. Continue only
                // at the next slot and only after a new user action.
                if (result != R.string.file_queued && result != R.string.file_group_pending) break
            }
        } finally {
            running = false
            pausing = false
        }
    }
}
