package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class PermissionTransitionTest {
    @Test fun onlyOneHintMayBelongToThePermissionWindow() {
        val window = PermissionTransition()
        assertFalse(window.consumeLeaveHint())
        window.launch {}
        assertTrue(window.consumeLeaveHint())
        assertFalse(window.consumeLeaveHint())
    }

    @Test fun pauseOrResultWithoutAHintCannotExemptALaterHomePress() {
        val window = PermissionTransition()
        window.launch {}
        window.end()
        assertFalse(window.consumeLeaveHint())
        window.launch {}
        window.end()
        assertFalse(window.consumeLeaveHint())
    }

    @Test fun rejectedLaunchDoesNotSuppressTheNextLock() {
        val window = PermissionTransition()
        assertThrows(IllegalStateException::class.java) { window.launch { error("unavailable") } }
        assertFalse(window.consumeLeaveHint())
    }
}
