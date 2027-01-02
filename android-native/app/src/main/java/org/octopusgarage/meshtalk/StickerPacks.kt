package org.octopusgarage.meshtalk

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
import uniffi.mesh_talk_mobile.MobileStickerPack
import uniffi.mesh_talk_mobile.StickerPackInfo

internal const val MAX_PACK_BYTES = 12 * 1024 * 1024

internal data class PackSelection(
    val handle: MobileStickerPack, val info: StickerPackInfo, val review: Boolean,
)

internal data class PackPage(val items: List<StickerPackInfo>, val more: Boolean, val synced: Boolean)
private data class PackSend(val index: UInt, val art: StickerThumbnail)

@Composable
internal fun StickerPacksScreen(page: AttachmentView, files: AttachmentController, choose: () -> Unit) {
    val pack = page.pack
    val back = { if (page.busy) files.close() else files.leavePack() }
    BackHandler(onBack = back)
    Column(Modifier.fillMaxSize().padding(horizontal = 12.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back))
            }
            Text(stringResource(R.string.sticker_packs), style = MaterialTheme.typography.titleLarge)
        }
        IdentityText(page.target.label, page.target.conversation)
        page.error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        when {
            page.busy -> {
                if (pack?.review == true) {
                    val total = pack.info.count.toInt()
                    Text(pack.info.name, style = MaterialTheme.typography.titleMedium)
                    Text("${files.checkedStickers} / $total")
                    LinearProgressIndicator(
                        progress = { files.checkedStickers.toFloat() / total }, modifier = Modifier.fillMaxWidth(),
                    )
                } else LinearProgressIndicator(Modifier.fillMaxWidth())
                OutlinedButton(onClick = files::close) { Text(stringResource(R.string.cancel)) }
            }
            pack == null -> PackList(files, choose)
            else -> key(pack) { PackDetails(files, page.target, pack) }
        }
    }
}

@Composable
private fun ColumnScope.PackList(files: AttachmentController, choose: () -> Unit) {
    val library = files.stickers
    var offset by remember { mutableIntStateOf(0) }
    var attempt by remember { mutableIntStateOf(0) }
    var data by remember { mutableStateOf<PackPage?>(null) }
    var failed by remember { mutableStateOf(false) }
    LaunchedEffect(offset, attempt) {
        failed = false
        data = null
        val result = library.packPage(offset)
        if (result != null && result.items.isEmpty() && !result.more && offset > 0) {
            offset -= 8
        } else {
            data = result
            failed = result == null
        }
    }
    Button(onClick = { files.pick(media = false, packPicker = true, launch = choose) }) {
        Text(stringResource(R.string.pack_choose))
    }
    val current = data
    when {
        failed -> TextButton(onClick = { attempt++ }) { Text(stringResource(R.string.sticker_retry)) }
        current == null -> LinearProgressIndicator(Modifier.fillMaxWidth())
        else -> {
            Text(stringResource(if (current.synced) R.string.sticker_synced else R.string.sticker_local),
                style = MaterialTheme.typography.bodySmall)
            if (current.items.isEmpty()) Text(stringResource(R.string.pack_empty), Modifier.padding(12.dp))
            LazyColumn(Modifier.weight(1f).fillMaxWidth()) {
                items(current.items, key = { it.id }) { item ->
                    TextButton(onClick = { files.openPack(item.id) }, modifier = Modifier.fillMaxWidth()) {
                        PackTitle(item)
                    }
                }
            }
            if (offset > 0 || current.more) Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                TextButton(onClick = { offset -= 8 }, enabled = offset > 0) { Text(stringResource(R.string.previous_page)) }
                TextButton(onClick = { offset += 8 }, enabled = current.more) { Text(stringResource(R.string.next_page)) }
            }
        }
    }
}

@Composable
private fun PackTitle(info: StickerPackInfo) {
    Column(Modifier.fillMaxWidth().padding(vertical = 10.dp)) {
        Text(info.name, style = MaterialTheme.typography.titleMedium)
        Text("${info.id} · v${info.version} · ${info.count}", style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun ColumnScope.PackDetails(files: AttachmentController, target: AttachmentTarget, pack: PackSelection) {
    var send by remember { mutableStateOf<PackSend?>(null) }
    var remove by remember { mutableStateOf(false) }
    PackTitle(pack.info)
    if (pack.review) {
        val synced by produceState<Boolean?>(null) { value = files.stickers.syncEnabled() }
        synced?.let { Text(stringResource(if (it) R.string.sticker_synced else R.string.sticker_local)) }
        Button(onClick = { files.applyPack(pack) }, enabled = synced != null) {
            Text(stringResource(if (pack.info.replaces) R.string.pack_replace else R.string.pack_install))
        }
        OutlinedButton(onClick = files::leavePack) { Text(stringResource(R.string.cancel)) }
        return
    }
    LazyColumn(Modifier.fillMaxWidth().weight(1f)) {
        items(pack.info.count.toInt()) { number ->
            val index = number.toUInt()
            var attempt by remember { mutableIntStateOf(0) }
            var loading by remember { mutableStateOf(true) }
            var image by remember { mutableStateOf<StickerThumbnail?>(null) }
            LaunchedEffect(attempt) {
                loading = true
                image = files.stickers.preview(pack, index)
                loading = false
            }
            val art = image
            Row(Modifier.heightIn(min = 88.dp).fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                when {
                    loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    art == null -> TextButton(onClick = { attempt++ }) { Text(stringResource(R.string.sticker_retry)) }
                    else -> TextButton(onClick = { send = PackSend(index, art) }, modifier = Modifier.fillMaxWidth()) {
                        Image(art.image.asImageBitmap(), null, Modifier.size(72.dp))
                        Text(art.card.summary(), Modifier.weight(1f).padding(start = 12.dp))
                    }
                }
            }
        }
    }
    TextButton(onClick = { remove = true }) { Text(stringResource(R.string.pack_remove)) }
    val chosen = send
    if (remove || chosen != null) {
        val cancel = { remove = false; send = null }
        AlertDialog(
            onDismissRequest = cancel,
            title = { Text(pack.info.name) },
            text = {
                if (chosen == null) Text(stringResource(R.string.pack_remove_confirm))
                else Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Image(chosen.art.image.asImageBitmap(), chosen.art.card.summary(),
                        Modifier.size(96.dp).align(Alignment.CenterHorizontally))
                    IdentityText(target.label, target.conversation)
                }
            },
            dismissButton = { TextButton(onClick = cancel) { Text(stringResource(R.string.cancel)) } },
            confirmButton = {
                TextButton(onClick = {
                    cancel()
                    if (chosen != null) files.sendPackSticker(target, pack, chosen.index) else files.applyPack(pack)
                }) { Text(stringResource(if (chosen != null) R.string.send_message else R.string.pack_remove)) }
            },
        )
    }
}
