package org.octopusgarage.meshtalk

import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.withContext
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.ReactionCount
import uniffi.mesh_talk_mobile.ReactionCounts

internal data class ReactionBatch(
    val choices: List<String> = emptyList(),
    val byMessage: Map<String, List<ReactionCount>> = emptyMap(),
    val cursor: String? = null,
    val failed: Boolean = false,
) {
    val complete get() = choices.isNotEmpty() && cursor == null && !failed

    fun append(page: ReactionCounts, targets: List<String>): ReactionBatch {
        require(!page.pending || (page.items.isEmpty() && page.next != null))
        val palette = if (cursor == null) page.choices else choices
        require(palette.size in 1..8 && page.items.size <= 128)
        val items = byMessage.toMutableMap()
        for (item in page.items) {
            require(item.id in targets && item.emoji in palette)
            val before = items[item.id].orEmpty()
            require(before.none { it.emoji == item.emoji })
            items[item.id] = before + item
        }
        return ReactionBatch(palette, items, page.next)
    }
}

internal class ReactionReader(
    private val io: CoroutineDispatcher,
    private val group: Boolean = false,
    private val owner: (String) -> MobileSession?,
) {
    // Release the serial dispatcher after every bounded query turn. Core's
    // preparation cursor can repeat while it advances the current projection.
    suspend fun load(account: String, targets: List<String>, previous: ReactionBatch): ReactionBatch {
        val session = owner(account) ?: return ReactionBatch()
        var result = if (previous.failed) ReactionBatch() else previous
        var restarted = false
        repeat(24) {
            try {
                val page = withContext(io) {
                    if (group) session.groupReactionCounts(account, targets, result.cursor)
                    else session.reactionCounts(account, targets, result.cursor)
                }
                if (owner(account) !== session) return ReactionBatch()
                result = result.append(page, targets)
                if (result.complete) return result
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (error: Exception) {
                if (error !is MobileException.Conflict || restarted) return ReactionBatch(failed = true)
                restarted = true
                result = ReactionBatch()
            }
        }
        return result
    }
}

internal class Reactions {
    var batch by mutableStateOf(ReactionBatch())
    var loading by mutableStateOf(true)
    var turn by mutableLongStateOf(0L)
}

@Composable
internal fun rememberReactions(
    account: String, targets: List<String>, revision: ULong?, reader: ReactionReader,
): Reactions {
    val state = remember(account, targets, revision) { Reactions() }
    LaunchedEffect(state, state.turn) {
        if (targets.isEmpty()) return@LaunchedEffect
        state.loading = true
        try {
            state.batch = reader.load(account, targets, state.batch)
        } finally {
            state.loading = false
        }
    }
    return state
}
