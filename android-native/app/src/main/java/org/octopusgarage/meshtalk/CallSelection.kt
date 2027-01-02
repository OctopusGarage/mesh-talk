package org.octopusgarage.meshtalk

// Android can report COMPLETE for an empty round before it supplies the
// first Wi-Fi interface. Recheck on SDK events within the setup deadline.
internal class LocalCallDescription {
    private var localSet = false
    private var complete = false
    private var relayDeadlineReached = false
    private var expectRelay = false
    var published = false
        private set

    fun applied(expectRelay: Boolean = false, read: () -> String?): String? {
        this.expectRelay = expectRelay
        localSet = true
        return candidate(read)
    }

    fun gathering(done: Boolean, read: () -> String?): String? {
        complete = done
        return candidate(read)
    }

    // Some UDP or TCP alternatives can remain blocked long after a
    // successful TURN allocation. Only the local setup owner may arm this.
    fun relayDeadline(read: () -> String?): String? {
        relayDeadlineReached = true
        return candidate(read)
    }

    fun candidate(read: () -> String?): String? {
        if (published || !localSet || !complete && !relayDeadlineReached) return null
        val text = read() ?: return null
        val candidates = text.lineSequence().filter { it.startsWith("a=candidate:") }
        // Wi-Fi can report a completed host-only round while the selected
        // office is answering the next interface. There is no second SDP.
        val allowHost = complete && (!expectRelay || relayDeadlineReached)
        if (candidates.none { allowHost || it.contains(" typ relay ") || it.endsWith(" typ relay") }) return null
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
