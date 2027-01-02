package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class FolderPlanTest {
    private fun entry(id: String, name: String = id, folder: Boolean = false, size: Long? = null) =
        TreeDocument(id, name, folder, size, null)
    private val root = entry("root", folder = true)

    @Test fun retainsEmptyFoldersAndFileNamesButNeverInterpretsDocumentIdsAsPaths() {
        val tree = folderPlan(root) { parent, _ ->
            when (parent) {
                "root" -> listOf(entry("opaque:/../id", "notes", true), entry("a", "empty", true))
                "opaque:/../id" -> listOf(entry("b", "photo", size = 40), entry("c", "log", size = 0))
                else -> emptyList()
            }
        }
        assertEquals(listOf("empty", "notes", "notes/log", "notes/photo"), tree.entries.map { it.names.joinToString("/") })
        assertEquals(40L, tree.bytes)
        val unknown = folderPlan(root) { _, _ -> listOf(entry("a")) }
        assertNull(unknown.bytes)
        assertNotEquals(unknown, folderPlan(root) { _, _ -> listOf(entry("a").copy(modified = 1)) })
    }

    @Test fun anEmptyRootIsACompleteTree() {
        val plan = folderPlan(root) { _, _ -> emptyList() }
        assertTrue(plan.entries.isEmpty())
        assertEquals(0L, plan.bytes)
    }

    @Test fun refusesCyclesDuplicatesUnsafePathsAndOversizedSelectionsBeforeReadingAnyBytes() {
        for (rows in listOf(
            listOf(root), listOf(entry("bad", "..")), listOf(entry("bad", "x/y")),
            listOf(entry("a"), entry("b", "A")), listOf(entry("same"), entry("same", "other")),
            listOf(entry("large", size = MAX_ATTACHMENT_BYTES)), listOf(entry("bad", size = -2)),
            List(513) { entry(it.toString()) },
        )) {
            assertThrows(IllegalArgumentException::class.java) { folderPlan(root) { _, _ -> rows } }
        }
        var calls = 0
        assertThrows(IllegalArgumentException::class.java) {
            folderPlan(root) { _, _ -> listOf(entry((++calls).toString(), folder = true)) }
        }
        assertEquals(17, calls)
    }
}
