package org.octopusgarage.meshtalk

import uniffi.mesh_talk_mobile.LinkSource

private val pairingCode = Regex("[0-9a-fA-F]{32}")

internal fun validPairingCode(code: String) = pairingCode.matches(code)

// Only public discovery results and rendering state. Secrets and confirmation
// stay in the current composition and are discarded on navigation or rotation.
internal data class SwitchView(
    val currentAccount: String,
    val sources: List<LinkSource> = emptyList(),
    val scanning: Boolean = false,
    val submitting: Boolean = false,
    val message: Int? = null,
) {
    fun canSubmit(current: String, source: LinkSource, confirmed: Boolean, password: String, code: String) =
        !scanning && !submitting && confirmed && current == currentAccount &&
            source.accountId != currentAccount && source in sources &&
            password.isNotBlank() && validPairingCode(code)
}
