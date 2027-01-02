package org.octopusgarage.meshtalk

import android.content.ContentResolver
import android.net.Uri
import android.os.Build
import android.provider.DocumentsContract
import android.provider.DocumentsContract.Document
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import uniffi.mesh_talk_mobile.MobileTransfer

private val columns = arrayOf(Document.COLUMN_DOCUMENT_ID, Document.COLUMN_DISPLAY_NAME,
    Document.COLUMN_MIME_TYPE, Document.COLUMN_SIZE, Document.COLUMN_LAST_MODIFIED, Document.COLUMN_FLAGS)

internal suspend fun ContentResolver.inspectTree(tree: Uri): FolderPlan {
    require(tree.scheme == ContentResolver.SCHEME_CONTENT && DocumentsContract.isTreeUri(tree))
    val context = currentCoroutineContext()
    fun rows(uri: Uri, limit: Int): List<TreeDocument> {
        context.ensureActive()
        return checkNotNull(query(uri, columns, null, null, null)).use { cursor ->
            check(!cursor.extras.getBoolean(DocumentsContract.EXTRA_LOADING))
            check(cursor.extras.getString(DocumentsContract.EXTRA_ERROR) == null)
            val indices = columns.map { cursor.getColumnIndex(it) }
            fun number(column: Int) = indices[column].takeIf { it >= 0 && !cursor.isNull(it) }?.let(cursor::getLong)
            val result = mutableListOf<TreeDocument>()
            while (cursor.moveToNext()) {
                context.ensureActive()
                require(result.size < limit)
                if (Build.VERSION.SDK_INT >= 29) {
                    check(((number(5)?.toInt() ?: 0) and Document.FLAG_PARTIAL) == 0)
                }
                val id = checkNotNull(cursor.getString(indices[0]))
                val name = checkNotNull(cursor.getString(indices[1]))
                val directory = checkNotNull(cursor.getString(indices[2])) == Document.MIME_TYPE_DIR
                result.add(TreeDocument(id, name, directory, if (directory) null else number(3), number(4)))
            }
            result
        }
    }
    val id = DocumentsContract.getTreeDocumentId(tree)
    val root = rows(DocumentsContract.buildDocumentUriUsingTree(tree, id), 1).single()
    require(root.token == id)
    return folderPlan(root) { token, limit ->
        rows(DocumentsContract.buildChildDocumentsUriUsingTree(tree, token), limit)
    }
}

internal suspend fun ContentResolver.copyFolder(
    tree: Uri, plan: FolderPlan, transfer: MobileTransfer, progress: suspend (Long) -> Unit,
): Long {
    check(inspectTree(tree) == plan)
    var total = 0L
    for (entry in plan.entries) {
        currentCoroutineContext().ensureActive()
        val document = entry.document
        transfer.folderEntry(entry.names, document.directory, document.bytes?.toULong())
        if (!document.directory) {
            val uri = DocumentsContract.buildDocumentUriUsingTree(tree, document.token)
            val count = copyDocument(this, uri, transfer, false) { progress(total + it) }
            total += count
        }
        transfer.finishEntry()
    }
    return total
}
