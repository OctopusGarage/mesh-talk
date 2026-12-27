package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.LinkSource

class AccountSwitchTest {
    @Test fun confirmationIsBoundToBothAccountIdsAndTheExactAuthorizingDevice() {
        val source = LinkSource("Alice", "target", "desktop")
        val view = SwitchView("old", sources = listOf(source))
        val code = "0123456789abcdef".repeat(2)
        fun accepts(
            page: SwitchView = view, peer: LinkSource = source, current: String = "old",
            confirmed: Boolean = true, password: String = "local", proof: String = code,
        ) = page.canSubmit(current, peer, confirmed, password, proof)
        assertTrue(accepts())
        assertFalse(accepts(current = "changed"))
        assertFalse(accepts(confirmed = false))
        assertFalse(accepts(peer = source.copy(accountId = "other")))
        assertFalse(accepts(peer = source.copy(deviceId = "laptop")))
        assertFalse(accepts(page = view.copy(sources = emptyList())))
        assertFalse(accepts(page = view.copy(scanning = true)))
        assertFalse(accepts(page = view.copy(submitting = true)))
        assertFalse(accepts(page = view.copy(currentAccount = "target"), current = "target"))
        assertFalse(accepts(password = " "))
        assertFalse(accepts(proof = "z".repeat(32)))
        assertFalse(accepts(proof = code.dropLast(1)))
    }
}
