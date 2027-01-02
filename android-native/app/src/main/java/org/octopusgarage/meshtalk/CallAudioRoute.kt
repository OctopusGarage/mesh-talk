package org.octopusgarage.meshtalk

// Android port ids and product names are local to one call. Never persist
// them, include them in signaling or send them to diagnostics.
internal data class CallOutput(val id: Int, val type: Int, val name: String)

internal data class CallRoutes(
    val outputs: List<CallOutput> = emptyList(),
    val active: CallOutput? = null,
    val preferred: CallOutput? = null,
    val pending: CallOutput? = null,
    val unavailable: Boolean = false,
)

// A successful API return acknowledges the request. The Android route
// callback or a fresh system snapshot establishes the actual audio path.
internal class RouteSelection {
    var value = CallRoutes()
        private set
    private var request: Any? = null

    fun observe(outputs: List<CallOutput>, active: CallOutput?) {
        val missing = value.preferred?.let { it !in outputs } == true
        if (missing || value.pending == active) request = null
        value = value.copy(
            outputs = outputs, active = active,
            pending = value.pending.takeIf { request != null },
            preferred = value.preferred.takeUnless { missing },
            unavailable = missing || value.unavailable,
        )
    }

    fun request(choice: CallOutput): Any? {
        if (choice !in value.outputs) {
            reject()
            return null
        }
        val key = Any()
        request = key.takeUnless { value.active == choice }
        value = value.copy(preferred = choice, pending = choice.takeIf { request != null }, unavailable = false)
        return request
    }

    fun automatic() {
        request = null
        value = value.copy(preferred = null, pending = null, unavailable = false)
    }

    fun reject() {
        request = null
        value = value.copy(preferred = null, pending = null, unavailable = true)
    }

    fun expire(key: Any): Boolean {
        if (key !== request) return false
        reject()
        return true
    }
}
