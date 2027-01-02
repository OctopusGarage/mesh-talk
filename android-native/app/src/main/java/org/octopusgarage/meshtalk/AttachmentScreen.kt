package org.octopusgarage.meshtalk

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.AttachmentStatus
import uniffi.mesh_talk_mobile.FileConsent
import uniffi.mesh_talk_mobile.Protection

internal enum class ReceiveAction(val label: Int) {
    Receive(R.string.file_accept), Decline(R.string.file_decline),
    Pause(R.string.file_pause), Resume(R.string.file_resume),
}

internal fun AttachmentStatus.receiveActions(oversized: Boolean): List<ReceiveAction> = buildList {
    if (ready || consent == FileConsent.AUTOMATIC) return@buildList
    when (consent) {
        FileConsent.ASK, FileConsent.DECLINED -> if (!oversized) add(ReceiveAction.Receive)
        FileConsent.ACCEPTED -> add(ReceiveAction.Pause)
        FileConsent.PAUSED -> if (!oversized) add(ReceiveAction.Resume)
        FileConsent.AUTOMATIC -> Unit
    }
    if (consent != FileConsent.DECLINED) add(ReceiveAction.Decline)
}

@Composable
internal fun AttachmentScreen(
    page: AttachmentView,
    files: AttachmentController,
    forwarding: ForwardController,
    choose: (Boolean) -> Unit,
    folder: () -> Unit,
    choosePack: () -> Unit,
    save: (String) -> Unit,
    camera: (CaptureKind, android.net.Uri) -> Unit,
) {
    var library by remember(page.target) { mutableStateOf(false) }
    if (page.packs && page.result == null && page.canUsePacks) {
        StickerPacksScreen(page, files, choosePack)
        return
    }
    if (library && !page.busy && page.result == null && !page.receiving && !page.selected &&
        page.target.imageProtection == null && page.protection == null) {
        StickerLibraryScreen(page.target, files) { library = false }
        return
    }
    AccountScreen(stringResource(R.string.file_attach), files::close) {
        page.sharingAs?.let {
            IdentityText(stringResource(R.string.share_from, it), page.target.account)
            Text(stringResource(R.string.share_file_only))
        }
        if (page.target.favorite != null) Text(stringResource(R.string.favorites) + " · " + page.target.label)
        else IdentityText(page.target.label, page.target.conversation)
        page.name?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
        page.bytes?.takeIf { it >= 0 }?.let { Text(stringResource(R.string.file_bytes, it)) }
        if (page.target.card?.encrypted == false) {
            Text(stringResource(R.string.file_plain), color = MaterialTheme.colorScheme.error)
        }
        page.error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        val video = files.video
        when {
            video != null -> VideoControls(video)
            page.editor != null && !page.busy -> PhotoEditor(page.editor, { files.cancelEdit(page) }, files::applyEdit)
            page.batch != null -> FileBatchReview(page.batch, page.busy, files)
            page.result != null -> {
                Text(stringResource(page.result))
                Button(onClick = files::close) { Text(stringResource(R.string.close)) }
            }
            page.busy -> {
                LinearProgressIndicator(Modifier.fillMaxWidth())
                if (files.copied > 0L) Text(stringResource(R.string.file_bytes, files.copied))
                OutlinedButton(onClick = files::close) { Text(stringResource(R.string.cancel)) }
            }
            else -> {
                if (page.oversized || (page.folder == null && page.bytes == 0L)) {
                    Text(stringResource(when {
                        page.sticker != null -> R.string.sticker_limit
                        page.protection != null -> R.string.image_limit
                        else -> R.string.file_limit
                    }),
                        color = MaterialTheme.colorScheme.error)
                }
                if (page.selected) {
                    page.folder?.let { plan ->
                        Text(stringResource(R.string.folder_review, plan.entries.size))
                        LazyColumn(Modifier.fillMaxWidth().heightIn(max = 240.dp)) {
                            items(plan.entries) { part ->
                                Text(part.names.joinToString("/") + if (part.document.directory) "/" else "",
                                    style = MaterialTheme.typography.bodySmall)
                            }
                        }
                    }
                    if (page.edited != null) {
                        Image(page.edited.preview.asImageBitmap(), page.name,
                            Modifier.fillMaxWidth().heightIn(max = 320.dp))
                        Text(stringResource(R.string.photo_review))
                    } else if (page.media) Text(stringResource(R.string.file_metadata))
                    if (page.canEditPhoto) {
                        OutlinedButton(onClick = files::startEdit) { Text(stringResource(R.string.photo_edit)) }
                    }
                    if (page.outgoingPhoto && page.sticker == null) PhotoProtection(page, files)
                    if (page.canChooseSticker) {
                        val draft = page.sticker
                        ChoiceRow(stringResource(R.string.send_sticker), draft != null, true) {
                            files.sticker(page, it)
                        }
                        if (draft != null) {
                            OutlinedTextField(
                                value = draft.label, onValueChange = { files.editSticker(draft, it) },
                                label = { Text(stringResource(R.string.sticker_label)) },
                                singleLine = true, isError = !validStickerLabel(draft.label),
                                supportingText = { Text(stringResource(R.string.sticker_label_limit)) },
                            )
                            if (!page.oversized) Text(stringResource(R.string.sticker_limit))
                        }
                    }
                    Button(onClick = files::confirm, enabled = page.canConfirm) {
                        Text(stringResource(if (page.receiving) R.string.save else R.string.send_message))
                    }
                } else if (page.receiving) {
                    ReceiveFile(page, files, forwarding, save)
                } else {
                    val protectedPhoto = page.target.imageProtection != null
                    if (!protectedPhoto) VoiceCapture(page.target, files)
                    if (files.voice.stage == VoiceStage.Idle && files.voice.take == null) {
                        if (protectedPhoto) Text(stringResource(R.string.image_limit))
                        else {
                            OutlinedButton(onClick = { library = true }) { Text(stringResource(R.string.my_stickers)) }
                            OutlinedButton(onClick = files::showPacks) { Text(stringResource(R.string.sticker_packs)) }
                            CameraActions(page, files, camera)
                            Text(stringResource(R.string.file_limit))
                            Text(stringResource(R.string.file_picker))
                            Button(onClick = { files.pick(false) { choose(false) } }) {
                                Text(stringResource(R.string.file_choose))
                            }
                            OutlinedButton(onClick = { files.pick(media = false, tree = true, launch = folder) }) {
                                Text(stringResource(R.string.folder_choose))
                            }
                        }
                        OutlinedButton(onClick = { files.pick(true) { choose(true) } }) {
                            Text(stringResource(R.string.file_photo))
                        }
                    }
                }
                TextButton(onClick = files::close) { Text(stringResource(R.string.cancel)) }
            }
        }
    }
}

@Composable
private fun ReceiveFile(
    page: AttachmentView, files: AttachmentController, forwarding: ForwardController, save: (String) -> Unit,
) {
    val status = page.status
    when {
        status == null -> {
            if (page.error == null) LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        status.ready -> {
            if (!page.oversized && page.name != null) {
                val card = page.target.card
                val seconds = card?.voiceSeconds()
                if (seconds != null) {
                    VoicePlayback(files.voice, seconds, files::playVoice)
                    page.voiceText?.let { Text(it) }
                    files.voice.problem?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                } else if (card?.previewableVideo() == true) {
                    OutlinedButton(onClick = files::playVideo) { Text(stringResource(R.string.video_play)) }
                } else if (card?.media == true && card.mime.startsWith("image/") &&
                    (page.bytes ?: Long.MAX_VALUE) <= 8 * 1024 * 1024) {
                    if (page.preview == null) {
                        OutlinedButton(onClick = files::preview) { Text(stringResource(R.string.file_preview)) }
                    } else {
                        val film = page.film
                        var image by remember(page.preview, film) { mutableStateOf(checkNotNull(page.preview)) }
                        LaunchedEffect(film) {
                            if (film != null) {
                                film.play { image = it }
                                files.stopSticker(film)
                            }
                        }
                        Image(image.asImageBitmap(), page.name, Modifier.fillMaxWidth().heightIn(max = 400.dp))
                        if (film != null) {
                            OutlinedButton(onClick = { files.stopSticker(film) }) {
                                Text(stringResource(R.string.voice_stop))
                            }
                        } else if (page.canReplay) {
                            OutlinedButton(onClick = files::preview) { Text(stringResource(R.string.sticker_replay)) }
                        }
                        if (card.forwardable && card.sticker == null) {
                            PhotoRecognition(page, files)
                        }
                    }
                }
                Text(stringResource(R.string.file_picker))
                Button(onClick = { files.pick(false) { save(page.name) } }, enabled = files.voice.stage == VoiceStage.Idle) {
                    Text(stringResource(R.string.file_save_as))
                }
                if (page.target.favorite == null && card?.favoritable == true) {
                    if (card.sticker != null) {
                        if (page.stickerSaved) Text(stringResource(R.string.sticker_saved))
                        else OutlinedButton(onClick = files::saveSticker) { Text(stringResource(R.string.sticker_save)) }
                    }
                    if (card.sticker == null && card.mime != "application/x-mesh-talk-directory-tar") {
                        if (page.savedToDrive) Text(stringResource(R.string.drive_saved))
                        else OutlinedButton(onClick = files::saveToDrive, enabled = files.voice.stage == VoiceStage.Idle) {
                            Text(stringResource(R.string.drive_save))
                        }
                    }
                    if (page.savedFavorite) Text(stringResource(R.string.favorite_saved))
                    else OutlinedButton(onClick = files::saveFavorite, enabled = files.voice.stage == VoiceStage.Idle) {
                        Text(stringResource(R.string.favorite_add))
                    }
                }
                if (page.target.card?.forwardable == true) {
                    var choosing by remember(page.target) { mutableStateOf(false) }
                    OutlinedButton(onClick = { choosing = true }) {
                        Text(stringResource(R.string.forward_messages))
                    }
                    if (choosing) ForwardFilePicker(page.target, forwarding) { choosing = false }
                }
            }
        }
        page.target.favorite != null -> {
            Text(stringResource(R.string.favorite_missing))
            OutlinedButton(onClick = files::retainFavorite) { Text(stringResource(R.string.favorite_retain)) }
        }
        else -> {
            if (status.consent == FileConsent.DECLINED) {
                Text(stringResource(R.string.file_declined))
            } else {
                Text(stringResource(R.string.file_progress, status.done.toLong(), status.total.toLong()))
            }
            if (status.consent == FileConsent.PAUSED) Text(stringResource(R.string.file_paused))
            for (action in status.receiveActions(page.oversized)) {
                if (action == ReceiveAction.Decline) {
                    OutlinedButton(onClick = { files.receiveAction(action) }) { Text(stringResource(action.label)) }
                } else {
                    Button(onClick = { files.receiveAction(action) }) { Text(stringResource(action.label)) }
                }
            }
        }
    }
    if (status?.ready != true && status?.consent != FileConsent.PAUSED) {
        TextButton(onClick = files::refresh) { Text(stringResource(R.string.try_again)) }
    }
}

@Composable
private fun PhotoProtection(page: AttachmentView, files: AttachmentController) {
    var choosing by remember(page) { mutableStateOf(false) }
    val mode = stringResource(page.protection?.action() ?: R.string.protection_normal)
    TextButton(onClick = { choosing = true }) { Text(stringResource(R.string.image_mode, mode)) }
    if (choosing) ComposerChoices(
        R.string.image_protection, R.string.image_limit, !page.busy,
        listOf(null, Protection.CLICK, Protection.AUTHENTICATE), page.protection,
        label = { it?.action() ?: R.string.protection_normal }, dismiss = { choosing = false },
        select = { files.protect(page, it) },
    )
}

@Composable
private fun CameraActions(
    page: AttachmentView, files: AttachmentController, open: (CaptureKind, android.net.Uri) -> Unit,
) {
    val prompt = LocalPermissionTransition.current
    val context = LocalContext.current
    val target = page.target
    var request by remember(target) { mutableStateOf<CaptureKind?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        prompt.end()
        val kind = request
        request = null
        if (kind != null) files.capture(target, kind, granted, open)
    }
    fun start(kind: CaptureKind) {
        val camera = Manifest.permission.CAMERA
        if (context.checkSelfPermission(camera) == PackageManager.PERMISSION_GRANTED) {
            files.capture(target, kind, true, open)
        } else {
            request = kind
            try {
                prompt.launch { permission.launch(camera) }
            } catch (_: RuntimeException) {
                request = null
                files.capture(target, kind, false, open)
            }
        }
    }
    Text(stringResource(R.string.camera_notice), style = MaterialTheme.typography.bodySmall)
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedButton(modifier = Modifier.weight(1f), enabled = request == null, onClick = { start(CaptureKind.Photo) }) {
            Text(stringResource(R.string.camera_photo))
        }
        OutlinedButton(modifier = Modifier.weight(1f), enabled = request == null, onClick = { start(CaptureKind.Video) }) {
            Text(stringResource(R.string.camera_video))
        }
    }
}

@Composable
private fun VoiceCapture(target: AttachmentTarget, files: AttachmentController) {
    val prompt = LocalPermissionTransition.current
    val context = LocalContext.current
    val voice = files.voice
    val clip = voice.take
    var request by remember(target) { mutableStateOf<AttachmentTarget?>(null) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        prompt.end()
        request?.let { files.microphone(it, granted) }
        request = null
    }
    when {
        voice.stage == VoiceStage.Recording -> {
            Button(onClick = voice::stopRecording) { Text(stringResource(R.string.voice_finish)) }
        }
        clip != null -> {
            VoicePlayback(voice, clip.seconds) { voice.play(clip) }
            TranscriptionReview(voice.transcript, clip, voice.caption, {
                voice.take === clip && voice.stage == VoiceStage.Idle
            }, voice::editCaption)
            OutlinedTextField(
                value = voice.caption, onValueChange = voice::editCaption,
                modifier = Modifier.fillMaxWidth(), maxLines = 5,
                label = { Text(stringResource(R.string.voice_caption)) },
            )
            Button(onClick = files::sendVoice, enabled = voice.canSend) {
                Text(stringResource(R.string.send_message))
            }
            TextButton(onClick = voice::clear) { Text(stringResource(R.string.discard)) }
        }
        voice.stage == VoiceStage.Idle -> {
            OutlinedButton(enabled = request == null, onClick = {
                val mic = Manifest.permission.RECORD_AUDIO
                if (context.checkSelfPermission(mic) == PackageManager.PERMISSION_GRANTED) {
                    files.microphone(target, true)
                } else {
                    request = target
                    try {
                        prompt.launch { permission.launch(mic) }
                    } catch (_: RuntimeException) {
                        request = null
                        files.microphone(target, false)
                    }
                }
            }) { Text(stringResource(R.string.voice_record)) }
        }
        else -> LinearProgressIndicator(Modifier.fillMaxWidth())
    }
    voice.problem?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
}

@Composable
private fun VoicePlayback(voice: VoiceAudio, seconds: Int, play: () -> Unit) {
    if (voice.stage == VoiceStage.Playing) {
        OutlinedButton(onClick = voice::stopPlayback) { Text(stringResource(R.string.voice_stop)) }
    } else {
        OutlinedButton(onClick = play, enabled = !voice.transcript.busy) {
            Text(stringResource(R.string.voice_play, seconds))
        }
    }
}

@Composable
private fun FileBatchReview(batch: FileBatch, busy: Boolean, files: AttachmentController) {
    val done = batch.receipts.size
    Text(stringResource(R.string.file_batch_progress, done, batch.items.size))
    if (busy) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        if (files.copied > 0L) Text(stringResource(R.string.file_bytes, files.copied))
        if (done + 1 < batch.items.size) {
            OutlinedButton(enabled = !batch.pausing, onClick = batch::pause) {
                Text(stringResource(if (batch.pausing) R.string.file_batch_pausing else R.string.file_batch_pause))
            }
        }
    }
    if (!batch.complete) TextButton(onClick = files::close) { Text(stringResource(R.string.cancel)) }
    batch.items.forEachIndexed { index, item ->
        HorizontalDivider()
        Text(item.name, style = MaterialTheme.typography.titleSmall)
        item.bytes?.takeIf { it >= 0 }?.let { Text(stringResource(R.string.file_bytes, it)) }
        when {
            !item.valid -> Text(stringResource(R.string.file_limit), color = MaterialTheme.colorScheme.error)
            index < done -> Text(stringResource(batch.receipts[index]))
            index == done && busy -> LinearProgressIndicator(Modifier.fillMaxWidth())
        }
    }
    if (batch.complete) {
        Button(onClick = files::close) { Text(stringResource(R.string.close)) }
    } else if (!busy) {
        Button(onClick = files::confirm, enabled = batch.valid) {
            Text(stringResource(if (done == 0) R.string.file_batch_send else R.string.file_batch_continue))
        }
    }
}

@Composable
private fun PhotoRecognition(page: AttachmentView, files: AttachmentController) {
    val locale = androidx.compose.ui.platform.LocalConfiguration.current.locales[0]
    var choosing by remember(page.target) { mutableStateOf(false) }
    val preferred = OcrLanguage.default(locale)
    OutlinedButton(onClick = files::readQr) { Text(stringResource(R.string.image_qr)) }
    Box {
        OutlinedButton(onClick = { choosing = true }) { Text(stringResource(R.string.image_read)) }
        DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }) {
            OcrLanguage.entries.sortedBy { it != preferred }.forEach { language ->
                DropdownMenuItem(text = { Text(language.label) }, onClick = {
                    choosing = false
                    files.readText(language)
                })
            }
        }
    }
    page.qrText?.let {
        Text(stringResource(R.string.image_qr_result), style = MaterialTheme.typography.titleSmall)
        androidx.compose.foundation.text.selection.SelectionContainer { Text(it) }
    }
    page.photoText?.let {
        Text(stringResource(R.string.image_read_result), style = MaterialTheme.typography.titleSmall)
        androidx.compose.foundation.text.selection.SelectionContainer { Text(it) }
    }
}
