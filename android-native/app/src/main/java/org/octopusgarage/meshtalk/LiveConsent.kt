package org.octopusgarage.meshtalk

import java.util.UUID

internal enum class LivePhase { Off, Starting, Online, Covered, Verifying }

// Main-thread lifetime of one user request. A service start, a stop action
// and an unlock result are each valid only for the request that issued them.
internal class LiveConsent(private val publish: (LivePhase) -> Unit = {}) {
    private var phase = LivePhase.Off
        set(value) {
            field = value
            publish(value)
        }
    var lease: String? = null
        private set
    private var attempt = 0L
    val covered get() = phase == LivePhase.Covered || phase == LivePhase.Verifying
    val ready get() = phase == LivePhase.Online || covered

    fun request(): String {
        check(phase == LivePhase.Off)
        val key = UUID.randomUUID().toString()
        lease = key
        phase = LivePhase.Starting
        return key
    }

    fun promote(key: String): Boolean {
        if (key != lease || phase != LivePhase.Starting) return false
        phase = LivePhase.Online
        return true
    }

    fun stop(key: String): Boolean {
        if (lease != key) return false
        clear()
        return true
    }

    fun clear() {
        lease = null
        attempt++
        phase = LivePhase.Off
    }

    fun cover(): Boolean {
        if (!ready) return false
        attempt++
        phase = LivePhase.Covered
        return true
    }

    fun verify(): Long? {
        if (phase != LivePhase.Covered) return null
        phase = LivePhase.Verifying
        return ++attempt
    }

    fun verifying(ticket: Long) = phase == LivePhase.Verifying && ticket == attempt

    fun complete(ticket: Long, valid: Boolean): Boolean {
        if (!verifying(ticket)) return false
        phase = if (valid) LivePhase.Online else LivePhase.Covered
        return valid
    }
}
