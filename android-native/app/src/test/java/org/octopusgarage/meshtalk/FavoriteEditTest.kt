package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.FavoriteVersion

class FavoriteEditTest {
    @Test fun pickerStartsAtTheSelectedMessageAndItsPreviousEligibleNeighbor() {
        val ids = List(40) { "id$it" } - "id38"
        assertEquals(37, pickerStart(ids, "id39"))
        assertEquals(0, pickerStart(ids, "id0"))
        assertEquals(0, pickerStart(ids, "removed"))
    }

    @Test fun noteChangesStayOnTheSelectedMessageAndUseTheOriginalVersion() {
        val version = FavoriteVersion("item", 7uL, "laptop")
        val original = FavoriteEdit(version, "Title", "Description", mapOf("a" to "Previous"), noteId = "b")
        val edited = original.withNote("👍".repeat(1000))
        assertSame(version, edited.version)
        assertEquals("Previous", edited.notes["a"])
        assertEquals("👍".repeat(1000), edited.notes["b"])
        assertSame(edited, edited.withNote("👍".repeat(1001)))
        assertEquals(original, edited.withNote(""))
        val titleOnly = original.copy(noteId = null)
        assertSame(titleOnly, titleOnly.withNote("wrong field"))
    }

    @Test fun savingNeverDropsAnExpiredOrMissingSelection() {
        val selection = setOf("new", "old")
        assertFalse(canSaveSelection(selection, setOf("new")))
        assertFalse(canSaveSelection(emptySet(), setOf("old")))
        assertTrue(canSaveSelection(selection, setOf("old", "middle", "new")))
    }
}
