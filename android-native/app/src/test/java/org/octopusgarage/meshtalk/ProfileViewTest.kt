package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MyProfile

class ProfileViewTest {
    private val original = MyProfile("account", "Alice", "", null, "revision")

    @Test fun onlyEditedValidIdleFormsCanBeSubmitted() {
        val page = ProfileView(original, original)
        assertFalse(page.canSave)
        assertFalse(ProfileView().canSave)
        val changed = page.copy(draft = original.copy(displayName = "  Alice 李  "))
        assertTrue(changed.canSave)
        assertFalse(changed.copy(busy = true).canSave)
        assertFalse(page.copy(draft = original.copy(displayName = "    ")).canSave)
        assertFalse(page.copy(draft = original.copy(displayName = "x\ny")).canSave)
        assertTrue(page.copy(draft = original.copy(avatar = "photo")).canSave)
    }

    @Test fun namesCountUnicodeScalarsAndBiosCountUtf8Bytes() {
        val page = ProfileView(original, original.copy(
            displayName = "🌐".repeat(50),
            bio = "界".repeat(682) + "12",
        ))
        assertTrue(page.canSave)
        assertFalse(page.copy(draft = original.copy(displayName = "🌐".repeat(51))).canSave)
        assertFalse(page.copy(draft = original.copy(bio = "界".repeat(683))).canSave)
    }

    @Test fun desktopOnlyThemesFallBackToSystem() {
        for (choice in AppTheme.entries) assertEquals(choice, AppTheme.from(choice.value))
        assertEquals(AppTheme.System, AppTheme.from("not-installed.desktop.pack"))
    }
}
