package org.octopusgarage.meshtalk

import java.util.Locale

internal data class TreeDocument(
    val token: String, val name: String, val directory: Boolean, val bytes: Long?, val modified: Long?,
)

internal data class TreePart(val names: List<String>, val document: TreeDocument)
internal data class FolderPlan(val root: TreeDocument, val entries: List<TreePart>, val bytes: Long?)

private const val MAX_TREE_ENTRIES = 512

// Document IDs are opaque. Build relative names exclusively from validated
// child rows and reject aliases, cycles and partial trees before review.
internal fun folderPlan(
    root: TreeDocument, children: (String, Int) -> List<TreeDocument>,
): FolderPlan {
    fun safe(document: TreeDocument) = document.token.isNotBlank() && document.token.length <= 4096 &&
        document.name.isNotBlank() && document.name.toByteArray().size <= 200 &&
        document.name.none { it in ":*?\"<>|" } &&
        document.name == documentName(document.name)
    require(root.directory && safe(root))
    val todo = ArrayDeque<TreePart>()
    todo.addLast(TreePart(emptyList(), root))
    val seen = mutableSetOf(root.token)
    val entries = mutableListOf<TreePart>()
    var total = 0L
    var known = true
    while (todo.isNotEmpty()) {
        val parent = todo.removeFirst()
        val limit = MAX_TREE_ENTRIES - entries.size
        val rows = children(parent.document.token, limit)
        require(rows.size <= limit)
        val names = mutableSetOf<String>()
        for (row in rows.sortedBy { it.name }) {
            require(safe(row) && seen.add(row.token) && names.add(row.name.lowercase(Locale.ROOT)))
            val path = parent.names + row.name
            require(path.size <= 16 && path.joinToString("/").toByteArray().size <= 512)
            val part = TreePart(path, row)
            entries.add(part)
            if (row.directory) {
                todo.addLast(part)
            } else if (row.bytes == null) {
                known = false
            } else {
                require(row.bytes in 0..MAX_ATTACHMENT_BYTES)
                total += row.bytes
            }
            require(total + 4096L * entries.size + 1024 <= MAX_ATTACHMENT_BYTES)
        }
    }
    return FolderPlan(root, entries, total.takeIf { known })
}
