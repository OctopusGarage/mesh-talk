package org.octopusgarage.meshtalk

import androidx.compose.runtime.staticCompositionLocalOf

internal val LocalPermissionTransition = staticCompositionLocalOf<PermissionTransition> {
    error("Missing permission transition owner")
}

// Activity-scoped and main-thread only. Android can deliver a leave hint
// immediately before pausing for its own permission window. Consume only
// that transition. Never exempt onStop or any subsequent Home press.
internal class PermissionTransition {
    private var entering = false

    fun launch(request: () -> Unit) {
        check(!entering)
        entering = true
        try {
            request()
        } catch (error: RuntimeException) {
            end()
            throw error
        }
    }

    fun consumeLeaveHint(): Boolean = entering.also { end() }

    fun end() {
        entering = false
    }
}
