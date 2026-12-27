package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class AccountRekeyTest {
    @Test fun onlyADifferentConfirmedPasswordAndAnyRequiredProofCanSubmit() {
        fun ready(next: String, repeat: String = next, proof: String = "factor", checked: Boolean = true) =
            rekeyReady("old password", next, repeat, proof, true, checked)
        assertTrue(ready("new password"))
        assertTrue(rekeyReady("old password", "new password", "new password", "", false, true))
        assertFalse(ready("new password", checked = false))
        assertFalse(ready("new password", proof = " "))
        assertFalse(ready("new password", repeat = "different"))
        assertFalse(ready(" old password "))
        assertFalse(ready("short"))
        assertFalse(ready("一".repeat(342)))
        assertTrue(ready("一".repeat(341)))
    }
}
