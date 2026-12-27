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
) {
    val valid get() = text.isNotBlank() && text.toByteArray().size <= MAX_BYTES

    fun edit(value: String) = if (value == text) this else copy(text = value, requestId = null)
    fun reply(id: String?) = if (id == replyTo) this else copy(replyTo = id, requestId = null)

    fun submit(): Composer {
        if (requestId != null) return this
        return copy(requestId = newRequestId())
    }

    fun accept(submitted: Composer) = if (this == submitted) Composer() else this

    companion object {
        fun open(draft: Draft, pending: PendingSend?) =
            if (pending != null && pending.requestId == draft.pendingRequest) Composer()
            else Composer(draft.text, draft.replyTo, draft.pendingRequest)

        const val MAX_BYTES = 8 * 1024
    }
}
