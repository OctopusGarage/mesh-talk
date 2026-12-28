package org.octopusgarage.meshtalk

import android.os.SystemClock
import uniffi.mesh_talk_mobile.Message
import uniffi.mesh_talk_mobile.MessageWindow

// Retention controls visibility on this device only. Keep it out of the
// disappearing-message badge and the rules for copying or forwarding.
private val Message.visibleFor: ULong? get() {
    val local = retainedForMs ?: return expiresInMs
    return expiresInMs?.coerceAtMost(local) ?: local
}

private fun sample(window: MessageWindow?) =
    if (window?.messages?.any { it.visibleFor != null } == true) SystemClock.elapsedRealtime() else 0L

// A conversation has one visible window. A refresh may replace only the
// window it started with. A page turn never reloads the draft or changes
// the authority of a send already in progress.
internal data class Timeline(
    val window: MessageWindow? = null,
    val anchor: String? = null,
    val busy: Boolean = false,
    val scrollRequest: Long = 0L,
    val focus: String? = null,
    val missing: Boolean = false,
    val sampledAt: Long = sample(window),
    private val followSend: Boolean = false,
) {
    val messages get() = window?.messages.orEmpty()
    val hasEarlier get() = window?.older == true
    val hasLater get() = window?.newer == true
    val scrollTarget get() = focus ?: anchor?.takeIf { scrollRequest > 0 }

    // Request the scroll only after the post-commit page has arrived.
    // Never steal the viewport from a jump or an in-flight page turn.
    fun afterSend() = if (busy || anchor != null) this else copy(followSend = true)

    fun afterRecall(id: String): Timeline {
        val changed = messages.map { row ->
            if (row.id == id) row.copy(text = "", recalled = true, unavailable = true)
            else row
        }
        return copy(window = window?.copy(messages = changed), busy = false)
    }

    fun afterErasing(id: String): Timeline {
        val index = messages.indexOfFirst { it.id == id }
        val remaining = messages.filterNot { it.id == id }
        val next = if (anchor == id) (remaining.getOrNull(index) ?: remaining.lastOrNull())?.id else anchor
        // Reposition at a retained neighbor without highlighting it as the
        // deleted search result. Unrelated deletions preserve the viewport.
        return copy(window = window?.copy(messages = remaining), anchor = next,
            scrollRequest = if (anchor == id) scrollRequest + 1 else scrollRequest,
            focus = focus?.takeUnless { it == id }, busy = false)
    }

    fun visible(now: Long) = if (sampledAt == 0L) messages else messages.filter { row ->
        row.visibleFor?.let { it > (now - sampledAt).coerceAtLeast(0).toULong() } ?: true
    }

    fun nextExpiry(now: Long): Long? {
        val elapsed = (now - sampledAt).coerceAtLeast(0).toULong()
        val next = messages.mapNotNull { it.visibleFor }.filter { it > elapsed }.minOrNull() ?: return null
        return (next - elapsed).coerceAtMost(Long.MAX_VALUE.toULong()).toLong()
    }

    fun position(rows: List<Message> = messages): Int? {
        val id = scrollTarget ?: return if (scrollRequest > 0) 0 else null
        val index = rows.indexOfFirst { it.id == id }
        return if (index < 0) null else rows.lastIndex - index
    }

    fun load(
        target: String? = anchor,
        scroll: Boolean = false,
        read: (String?) -> MessageWindow,
    ): Timeline {
        val page = read(target)
        // A quote that has disappeared cannot silently jump to another row.
        // If the current page itself became ineligible, discard it.
        if (page.missing) {
            if (anchor != target) return copy(busy = false, missing = true)
            return Timeline(window = read(null), scrollRequest = scrollRequest + 1, missing = true)
        }
        val move = scroll || (followSend && target == null)
        return copy(
            window = page, sampledAt = sample(page), anchor = target, busy = false, missing = false,
            scrollRequest = if (move) scrollRequest + 1 else scrollRequest,
            focus = if (move) target else focus?.takeIf { it == target },
            followSend = false,
        )
    }
}
