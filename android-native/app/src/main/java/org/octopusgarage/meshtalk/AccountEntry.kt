package org.octopusgarage.meshtalk

internal enum class AccountForm { SignIn, Unlock, Create }

// Signed-out UI contains no names, paths, or credentials from another user.
internal data class AccountEntry(
    val named: Boolean,
    val legacy: Boolean,
    private val original: Boolean = legacy && !named,
    private val adding: Boolean = false,
) {
    val hasAccounts get() = named || legacy
    val form get() = when {
        adding || !hasAccounts -> AccountForm.Create
        original -> AccountForm.Unlock
        else -> AccountForm.SignIn
    }

    fun select(next: AccountForm) = when (next) {
        AccountForm.SignIn -> if (named) copy(original = false, adding = false) else this
        AccountForm.Unlock -> if (legacy) copy(original = true, adding = false) else this
        AccountForm.Create -> copy(adding = hasAccounts)
    }

    fun back() = if (adding) copy(adding = false) else AccountEntry(named, legacy)
}
