package org.octopusgarage.meshtalk

import android.os.SystemClock
import androidx.compose.runtime.getValue
import androidx.compose.runtime.referentialEqualityPolicy
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.mesh_talk_mobile.TransferPage

internal data class FileSource(val id: String, val name: String, val group: Boolean)

internal sealed interface TransferPosition {
    data class Recent(val start: SearchPosition = SearchPosition.Accounts()) : TransferPosition
    data class Earlier(val source: FileSource, val before: String) : TransferPosition
}

internal data class FileSection(val source: FileSource, val page: TransferPage?)
internal data class TransferResult(
    val sections: List<FileSection>, val next: TransferPosition?, val sampledAt: Long,
) {
    val lifetime = sections.mapNotNull { it.page?.refreshAfterMs }.minOrNull()?.toLong()
}

// Remember only navigation across a card visit. Files, statuses and grants
// never enter saved instance state. Lock discards every position.
internal class TransferBrowser(private val access: MessageAccess, private val files: AttachmentController) {
    private val previous = ArrayDeque<TransferPosition>()
    var position by mutableStateOf<TransferPosition?>(null, referentialEqualityPolicy())
        private set
    val hasPrevious get() = previous.isNotEmpty()

    fun open() {
        previous.clear()
        position = TransferPosition.Recent()
    }

    fun move(from: TransferPosition, to: TransferPosition) {
        if (position !== from || to == from) return
        if (previous.size == 32) previous.removeFirst()
        previous.addLast(from)
        position = to
    }

    fun back() {
        position = previous.removeLastOrNull()
    }

    fun close() {
        previous.clear()
        position = null
    }

    suspend fun read(from: TransferPosition): TransferResult? {
        if (position !== from) return null
        val sampledAt = SystemClock.elapsedRealtime()
        if (from is TransferPosition.Earlier) {
            val page = access(false) { it.transferPage(from.source.id, from.before) } ?: return null
            val next = page.before?.let { TransferPosition.Earlier(from.source, it) }
            return TransferResult(listOf(FileSection(from.source, page)), next, sampledAt).takeIf { position === from }
        }
        val sources = transferTargets((from as TransferPosition.Recent).start,
            accounts = { first -> access(false) { it.searchTargets(first) } },
            groups = { after ->
                if (position === from) access(false) { it.groups(after) } else null
            }) ?: return null
        val sections = mutableListOf<FileSection>()
        for (target in sources.targets) {
            if (position !== from) return null
            val source = when (target) {
                is SearchTarget.Account -> FileSource(target.id, target.peer.name, false)
                is SearchTarget.Group -> FileSource(target.id, target.name, true)
            }
            val page = access(false) { it.transferPage(source.id, null) }
            if (page == null || page.items.isNotEmpty() || page.before != null) {
                sections.add(FileSection(source, page))
            }
        }
        val next = sources.next?.let { TransferPosition.Recent(it) }
        return TransferResult(sections, next, sampledAt).takeIf { position === from }
    }

    suspend fun select(from: TransferPosition, source: FileSource, label: String, id: String): Boolean {
        if (position !== from) return false
        val card = access(false) { it.transferCard(source.id, id) } ?: return false
        return position === from && files.openTransfer(source.id, label, id, card)
    }
}
