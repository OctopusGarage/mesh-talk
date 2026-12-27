package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class AccountEntryTest {
    @Test fun addAndBackRespectTheExistingSignInMethod() {
        val fresh = AccountEntry(named = false, legacy = false)
        assertEquals(AccountForm.Create, fresh.form)
        assertFalse(fresh.hasAccounts)
        assertEquals(fresh, fresh.select(AccountForm.SignIn))
        for (legacy in listOf(false, true)) {
            val entry = AccountEntry(named = !legacy, legacy = legacy)
            assertTrue(entry.hasAccounts)
            assertEquals(if (legacy) AccountForm.Unlock else AccountForm.SignIn, entry.form)
            val add = entry.select(AccountForm.Create)
            assertEquals(AccountForm.Create, add.form)
            assertEquals(entry, add.back())
            assertEquals(entry, entry.select(if (legacy) AccountForm.SignIn else AccountForm.Unlock))
        }
    }

    @Test fun keepingAnOriginalPasswordOnlyProfileDoesNotGrantAccessToANamedAccount() {
        val both = AccountEntry(named = true, legacy = true)
        assertEquals(AccountForm.SignIn, both.form)
        val original = both.select(AccountForm.Unlock)
        assertEquals(AccountForm.Unlock, original.form)
        assertEquals(both, original.back())
        assertEquals(original, original.select(AccountForm.Create).back())
        assertEquals(both, both.select(AccountForm.Create).back())
    }
}
