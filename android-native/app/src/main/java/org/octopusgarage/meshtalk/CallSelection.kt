package org.octopusgarage.meshtalk

// Android can report COMPLETE for an empty round before it supplies the
// first Wi-Fi interface. Recheck on SDK events within the setup deadline.
internal class LocalCallDescription {
    private var localSet = false
    private var complete = false
    var published = false
        private set

    fun applied(read: () -> String?): String? {
        localSet = true
        return candidate(read)
    }

    fun gathering(done: Boolean, read: () -> String?): String? {
        complete = done
        return candidate(read)
    }

    fun candidate(read: () -> String?): String? {
        if (published || !complete || !localSet) return null
        val text = read() ?: return null
        if (text.lineSequence().none { it.startsWith("a=candidate:") }) return null
        published = true
        return text
    }
}

// The account is the user's choice. Only a device from its verified ring
// set may supply the SDP applied to this connection.
internal class CallSelection(val account: String, val id: String, devices: List<String>) {
    private val ringing = devices.asSequence().distinct().take(64).toMutableSet()
    private val acknowledged = mutableSetOf<String>()
    val targets: Set<String> get() = ringing.toSet()
    var winner: String? = null
        private set
    val unconfirmed get() = if (winner == null) ringing - acknowledged else emptySet()

    fun accepts(account: String, device: String, id: String) =
        this.account == account && this.id == id && device in ringing

    fun acknowledge(device: String) = device in ringing && acknowledged.add(device)

    // null rejects a competing device. An empty set also covers a lost
    // grant to the winner, which can be repeated without switching peers.
    fun pick(device: String): Set<String>? {
        if (device !in ringing) return null
        winner = device
        val others = ringing - device
        ringing.removeAll(others)
        return others
    }

    fun finish(device: String): Boolean = ringing.remove(device) && ringing.isEmpty()
}

internal class RecentCalls {
    private val retired = linkedMapOf<Pair<String, String>, Long>()

    fun retire(device: String, id: String, now: Long) {
        val key = device to id
        retired.remove(key)
        retired[key] = now + 60_000
        if (retired.size > 128) retired.remove(retired.keys.first())
    }

    fun contains(device: String, id: String, now: Long) = (retired[device to id] ?: 0L) > now
    fun clear() = retired.clear()
}
