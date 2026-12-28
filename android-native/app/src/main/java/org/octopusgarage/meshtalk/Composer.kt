package org.octopusgarage.meshtalk

import java.security.SecureRandom
import uniffi.mesh_talk_mobile.Draft
import uniffi.mesh_talk_mobile.PendingSend

private val random = SecureRandom()

internal fun newRequestId(): String {
    val bytes = ByteArray(32).also { random.nextBytes(it) }
    return bytes.joinToString("") { "%02x".format(it) }
}

internal data class Composer(
    val text: String = "",
    val replyTo: String? = null,
    val requestId: String? = null,
    val expiresAtMs: ULong? = null,
) {
    val valid get() = text.isNotBlank() && text.toByteArray().size <= MAX_BYTES

    fun edit(value: String) = if (value == text) this else Composer(value, replyTo)
    fun reply(id: String?) = if (id == replyTo) this else Composer(text, id)

    fun deadline(durationMs: ULong?, nowMs: Long = System.currentTimeMillis()): ULong? =
        if (requestId != null) expiresAtMs else durationMs?.let { nowMs.toULong() + it }

    fun expired(nowMs: Long = System.currentTimeMillis()) = expiresAtMs?.let { it <= nowMs.toULong() } == true

    fun submit(durationMs: ULong? = null, nowMs: Long = System.currentTimeMillis()): Composer {
        if (requestId != null) return this
        return copy(requestId = newRequestId(), expiresAtMs = deadline(durationMs, nowMs))
    }

    fun accept(submitted: Composer) = if (this == submitted) Composer() else this

    companion object {
        fun open(draft: Draft, pending: PendingSend?) =
            if (pending != null && pending.requestId == draft.pendingRequest) Composer()
            else Composer(draft.text, draft.replyTo, draft.pendingRequest)

        const val MAX_BYTES = 8 * 1024
    }
}

internal fun PendingSend.expired(nowMs: Long = System.currentTimeMillis()) =
    expiresAtMs?.let { it <= nowMs.toULong() } == true
