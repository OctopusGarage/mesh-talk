package org.octopusgarage.meshtalk

import androidx.compose.runtime.*
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.withContext
import uniffi.mesh_talk_mobile.FavoriteCard
import uniffi.mesh_talk_mobile.FavoritePage
import uniffi.mesh_talk_mobile.FavoriteVersion
import uniffi.mesh_talk_mobile.MobileSession

internal data class FavoriteEdit(
    val version: FavoriteVersion,
    val title: String,
    val description: String,
    val notes: Map<String, String>,
    val noteId: String? = null,
) {
    constructor(card: FavoriteCard, noteId: String? = null) :
        this(card.version, card.title, card.description, card.notes, noteId)

    fun withNote(value: String): FavoriteEdit {
        val id = noteId ?: return this
        if (value.codePointCount(0, value.length) > 1000) return this
        return copy(notes = if (value.isEmpty()) notes - id else notes + (id to value))
    }
}

internal fun canSaveSelection(ids: Set<String>, eligible: Set<String>) =
    ids.isNotEmpty() && eligible.containsAll(ids)

internal class MessageAccess(
    private val io: CoroutineDispatcher,
    private val current: () -> MobileSession?,
    private val changed: (MobileSession) -> Unit,
) {
    suspend operator fun <T> invoke(write: Boolean, action: (MobileSession) -> T): T? {
        val owner = current() ?: return null
        return try {
            withContext(io) { action(owner) }.takeIf { owner === current() }
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            null
        } finally {
            if (write && owner === current()) changed(owner)
        }
    }

}

internal data class FavoritePosition(val query: String = "", val offsets: List<UInt> = listOf(0u))

internal class FavoriteController(private val access: MessageAccess) {
    var position by mutableStateOf<FavoritePosition?>(null)
        private set

    fun open(at: FavoritePosition = FavoritePosition()) { position = at }
    fun close() { position = null }

    suspend fun load(query: String, offset: UInt): FavoritePage? =
        access(false) { it.favorites(query, offset) }

    suspend fun save(account: String, message: String) =
        access(true) { it.favoriteText(account, message) } != null

    suspend fun saveSelection(account: String, anchor: String?, ids: Set<String>) =
        access(true) { it.favoriteMessages(account, anchor, ids.toList()) } != null

    suspend fun update(edit: FavoriteEdit) =
        access(true) { it.editFavorite(edit.version, edit.title, edit.description, edit.notes) } != null

    suspend fun remove(version: FavoriteVersion) =
        access(true) { it.removeFavorite(version) } != null
}
