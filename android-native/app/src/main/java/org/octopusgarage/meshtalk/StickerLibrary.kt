package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import uniffi.mesh_talk_mobile.SavedStickerRef
import uniffi.mesh_talk_mobile.StickerCard
import uniffi.mesh_talk_mobile.StickerPage

internal data class StickerThumbnail(val card: StickerCard, val tag: String, val image: Bitmap)

internal class StickerLibrary(private val access: MessageAccess) {
    private val artwork = Mutex()
    var invalidate: (() -> Unit)? = null

    suspend fun page(offset: UInt) = access(false) { it.savedStickers(offset) }
    suspend fun remove(item: SavedStickerRef) = access(false) { it.removeSticker(item) } != null
    suspend fun tag(item: SavedStickerRef, value: String) = access(false) { it.tagSticker(item, value) } != null

    suspend fun syncEnabled() = access(false) { it.deviceOverview().appearanceEnabled }

    suspend fun packPage(offset: Int): PackPage? {
        val ids = access(false) { it.stickerPackIds() } ?: return null
        val synced = syncEnabled() ?: return null
        // Themes and avatar collections share the namespace. Read at most
        // one archive at a time and keep only titles on the list screen.
        val details = ids.drop(offset).take(8).mapNotNull { id ->
            access(false) { owner -> owner.openStickerPack(id).use { it.details() } }
        }
        return PackPage(details, ids.size > offset + 8, synced)
    }

    suspend fun preview(item: SavedStickerRef) = thumbnail { access(false) { it.savedSticker(item) } }

    suspend fun preview(item: PackSelection, index: UInt) = thumbnail {
        try {
            withContext(Dispatchers.Default) { item.handle.checkMember(index) }
            access(false) { it.packSticker(item.handle, index) }
        } catch (cancel: kotlinx.coroutines.CancellationException) {
            throw cancel
        } catch (_: Exception) {
            null
        }
    }

    private suspend fun thumbnail(read: suspend () -> uniffi.mesh_talk_mobile.SavedSticker?) = artwork.withLock {
        val result = read() ?: return@withLock null
        withContext(Dispatchers.Default) {
            try {
                StickerThumbnail(result.card, result.tag, AvatarImage.stickerThumbnail(result.bytes))
            } catch (_: IllegalArgumentException) {
                null
            } catch (_: IllegalStateException) {
                null
            }
        }
    }
}

private enum class StickerAction { Send, Remove, Tag }
private data class StickerChoice(
    val item: SavedStickerRef, val action: StickerAction, val thumbnail: StickerThumbnail?,
)

@Composable
internal fun StickerLibraryScreen(target: AttachmentTarget, files: AttachmentController, back: () -> Unit) {
    val library = files.stickers
    val scope = rememberCoroutineScope()
    var offset by remember { mutableStateOf(0u) }
    var revision by remember { mutableLongStateOf(0L) }
    var page by remember { mutableStateOf<StickerPage?>(null) }
    var failed by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var selection by remember { mutableStateOf<StickerChoice?>(null) }
    var tag by remember { mutableStateOf("") }

    BackHandler { if (selection != null) selection = null else back() }
    DisposableEffect(library) {
        library.invalidate = { revision++ }
        onDispose { library.invalidate = null }
    }
    LaunchedEffect(offset, revision) {
        val result = library.page(offset)
        failed = result == null
        if (result != null && result.items.isEmpty() && offset > 0u) {
            offset -= 20u
            return@LaunchedEffect
        }
        page = result
        if (selection?.item !in result?.items.orEmpty()) selection = null
    }
    fun update(action: suspend () -> Boolean) {
        if (busy) return
        busy = true
        scope.launch {
            if (action()) revision++ else failed = true
            busy = false
        }
    }
    Column(Modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
            }
            Text(stringResource(R.string.my_stickers), style = MaterialTheme.typography.titleLarge)
        }
        IdentityText(target.label, target.conversation)
        val visible = page
        if (busy || visible == null && !failed) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (failed) TextButton(onClick = { failed = false; revision++ }) {
            Text(stringResource(R.string.sticker_retry))
        }
        if (visible != null) {
            Text(stringResource(if (visible.syncEnabled) R.string.sticker_synced else R.string.sticker_local),
                style = MaterialTheme.typography.bodySmall)
            if (visible.items.isEmpty()) Text(stringResource(R.string.sticker_empty), Modifier.padding(16.dp))
            key(offset) {
                LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                    items(visible.items, key = { it.hash }) { item ->
                        var art by remember(item) { mutableStateOf<StickerThumbnail?>(null) }
                        var ready by remember(item) { mutableStateOf(false) }
                        var retry by remember(item) { mutableIntStateOf(0) }
                        LaunchedEffect(item, retry) {
                            ready = false
                            art = library.preview(item)
                            ready = true
                        }
                        val sticker = art
                        Row(Modifier.fillMaxWidth().padding(vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically) {
                            if (sticker != null) {
                                TextButton(onClick = { selection = StickerChoice(item, StickerAction.Send, sticker) },
                                    enabled = !busy, modifier = Modifier.weight(1f)) {
                                    Image(sticker.image.asImageBitmap(), null, Modifier.size(64.dp))
                                    Column(Modifier.weight(1f).padding(start = 10.dp)) {
                                        Text(sticker.card.summary(), maxLines = 2)
                                        if (sticker.tag.isNotEmpty()) Text(sticker.tag, maxLines = 2)
                                    }
                                }
                                TextButton(enabled = !busy, onClick = {
                                    tag = sticker.tag
                                    selection = StickerChoice(item, StickerAction.Tag, sticker)
                                }) { Text(stringResource(R.string.sticker_tag)) }
                            } else if (!ready) {
                                LinearProgressIndicator(Modifier.weight(1f))
                            } else {
                                TextButton(modifier = Modifier.weight(1f), onClick = { retry++ }) {
                                    Text(stringResource(R.string.sticker_retry))
                                }
                            }
                            TextButton(enabled = ready && !busy, onClick = { selection = StickerChoice(item, StickerAction.Remove, sticker) }) {
                                Text(stringResource(R.string.sticker_remove))
                            }
                        }
                    }
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(onClick = { page = null; offset -= 20u }, enabled = !busy && offset > 0u) {
                    Text(stringResource(R.string.previous_page))
                }
                TextButton(onClick = { page = null; offset += 20u }, enabled = !busy && visible.more) {
                    Text(stringResource(R.string.next_page))
                }
            }
        }
    }

    selection?.let { (item, action, thumbnail) ->
        val label = when (action) {
            StickerAction.Send -> R.string.send_message
            StickerAction.Remove -> R.string.sticker_remove
            StickerAction.Tag -> R.string.save
        }
        AlertDialog(
            onDismissRequest = { selection = null },
            title = { Text(stringResource(R.string.my_stickers)) },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (thumbnail != null) {
                        Image(thumbnail.image.asImageBitmap(), thumbnail.card.summary(),
                            Modifier.size(96.dp).align(Alignment.CenterHorizontally))
                    }
                    when (action) {
                        StickerAction.Send -> IdentityText(target.label, target.conversation)
                        StickerAction.Remove -> Text(stringResource(R.string.sticker_remove_confirm))
                        StickerAction.Tag -> OutlinedTextField(value = tag, singleLine = true, onValueChange = {
                            if (it.codePointCount(0, it.length) <= 80) tag = it
                        }, label = { Text(stringResource(R.string.sticker_tag)) })
                    }
                }
            },
            dismissButton = { TextButton(onClick = { selection = null }) { Text(stringResource(R.string.cancel)) } },
            confirmButton = {
                TextButton(enabled = !busy, onClick = {
                    selection = null
                    when (action) {
                        StickerAction.Send -> { back(); files.sendSticker(target, item) }
                        StickerAction.Remove -> update { library.remove(item) }
                        StickerAction.Tag -> update { library.tag(item, tag.trim().replace(Regex("\\s+"), " ")) }
                    }
                }) { Text(stringResource(label)) }
            },
        )
    }
}
