package org.octopusgarage.meshtalk

import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.snapshotFlow
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle

internal fun readable(offset: Int, size: Int, start: Int, end: Int): Boolean {
    val required = minOf(size, end - start)
    if (required <= 0) return false
    val intersection = minOf(end, offset + size) - maxOf(start, offset)
    return intersection * 2 >= required
}

@Composable
internal fun VisibleReads(account: String, page: Timeline, list: LazyListState, phone: PhoneModel) {
    val owner = LocalLifecycleOwner.current
    LaunchedEffect(owner, account, page.messages, list) {
        val eligible = page.messages.filter { it.unread && !it.mine && !it.unavailable }.map { it.id }.toSet()
        if (eligible.isEmpty()) return@LaunchedEffect
        owner.lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            snapshotFlow {
                if (list.isScrollInProgress) return@snapshotFlow emptyList<String>()
                val layout = list.layoutInfo
                layout.visibleItemsInfo.mapNotNull { row ->
                    val id = row.key as? String ?: return@mapNotNull null
                    id.takeIf { it in eligible && readable(row.offset, row.size,
                        layout.viewportStartOffset, layout.viewportEndOffset) }
                }
            }.collect { ids ->
                if (ids.isNotEmpty()) phone.markVisible(account, ids)
            }
        }
    }
}
