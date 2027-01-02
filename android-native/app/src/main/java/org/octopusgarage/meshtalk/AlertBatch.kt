package org.octopusgarage.meshtalk

import java.util.UUID

internal enum class AlertAction { Post, Keep, Clear }

// Only chats which actually contributed to the visible summary can keep
// it alive. Reading another device's history must never resurrect it.
internal class AlertBatch {
    private var shown = emptySet<String>()

    // One opaque, short-lived ticket per replacement summary. The system
    // never receives a destination, even for a single chat.
    private data class Tap(val id: String, val chat: String?, val posted: Long)
    private var tap: Tap? = null

    fun ticket(now: Long): String {
        val value = Tap(UUID.randomUUID().toString(), shown.singleOrNull(), now)
        tap = value
        return value.id
    }

    fun take(id: String, now: Long): String? {
        val pending = tap?.takeIf { it.id == id } ?: return null
        tap = null
        return pending.chat?.takeIf { it in shown && now - pending.posted in 0L until 60_000L }
    }

    fun update(fresh: List<String>, active: List<String>, open: String?): AlertAction {
        val before = shown
        val unread = active.toMutableSet().apply { if (open != null) remove(open) }
        val additions = fresh.filter { it in unread }
        shown = before.intersect(unread) + additions
        if (additions.isNotEmpty() || tap?.chat !in shown) tap = null
        return when {
            additions.isNotEmpty() -> AlertAction.Post
            before.isNotEmpty() && shown.isEmpty() -> AlertAction.Clear
            else -> AlertAction.Keep
        }
    }
}
