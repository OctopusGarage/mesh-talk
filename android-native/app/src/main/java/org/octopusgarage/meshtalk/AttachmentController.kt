package org.octopusgarage.meshtalk

import android.app.Application
import android.content.ContentResolver
import android.graphics.Bitmap
import android.net.Uri
import android.provider.OpenableColumns
import java.io.ByteArrayOutputStream
import kotlin.coroutines.coroutineContext
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import uniffi.mesh_talk_mobile.*

internal const val MAX_ATTACHMENT_BYTES = 128L * 1024 * 1024
private const val MAX_PHOTO_EDIT = 8 * 1024 * 1024
private const val MAX_PROTECTED_BYTES = 16L * 1024 * 1024
internal const val ATTACHMENT_CHUNK = 256 * 1024

internal fun documentName(raw: String?): String {
    val name = raw.orEmpty().substringAfterLast('/').substringAfterLast('\\')
        .filterNot { it.isISOControl() || it in '\u202a'..'\u202e' || it in '\u2066'..'\u2069' }
        .trim().trimEnd('.')
    // A provider display name is untrusted. Only explicit sticker sends
    // can request Core's reserved presentation markers.
    val ordinary = if (name.startsWith("mt-sticker-v1-") || name.startsWith("mt-sticker-v2-")) "_$name" else name
    return ordinary.takeIf { it.isNotEmpty() && it.length <= 255 && it.encodeToByteArray().size <= 255 }
        ?: "attachment"
}

internal fun ContentResolver.describeDocument(uri: Uri): DocumentInfo {
    val fields = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
    return query(uri, fields, null, null, null)?.use { data ->
        if (!data.moveToFirst()) return@use null
        val title = data.getColumnIndex(fields[0])
        val length = data.getColumnIndex(fields[1])
        DocumentInfo(documentName(if (title >= 0) data.getString(title) else null),
            if (length < 0 || data.isNull(length)) null else data.getLong(length))
    } ?: DocumentInfo("attachment", null)
}

internal data class AttachmentTarget(
    val account: String, val device: String, val conversation: String, val label: String,
    val message: String? = null, val card: FileCard? = null,
    val imageProtection: Protection? = null,
    val favorite: FavoriteAttachmentRef? = null,
) {
    fun matches(identity: PhoneIdentity) = identity.accountId == account && identity.deviceId == device
}

// An editor survives consecutive IME callbacks within a frame. Deselecting
// the sticker retires it, even if the user selects the same photo again.
internal data class StickerDraft(val label: String = "", val editor: Any = Any())

internal data class AttachmentView(
    val target: AttachmentTarget,
    val status: AttachmentStatus? = null,
    val busy: Boolean = false,
    val selected: Boolean = false,
    val media: Boolean = false,
    val name: String? = target.card?.name,
    val bytes: Long? = target.card?.size?.toLong(),
    val result: Int? = null,
    val error: Int? = null,
    val preview: Bitmap? = null,
    val film: StickerFilm? = null,
    val canReplay: Boolean = false,
    val editor: Bitmap? = null,
    val edited: EditedPhoto? = null,
    val qrText: String? = null,
    val photoText: String? = null,
    val voiceText: String? = null,
    val savedFavorite: Boolean = false,
    val savedToDrive: Boolean = false,
    val stickerSaved: Boolean = false,
    val sharingAs: String? = null,
    val protection: Protection? = target.imageProtection,
    val sticker: StickerDraft? = null,
    val batch: FileBatch? = null,
    val folder: FolderPlan? = null,
    val packs: Boolean = false,
    val pack: PackSelection? = null,
) {
    val canUsePacks get() = !receiving && !selected && result == null && target.imageProtection == null && protection == null
    val receiving get() = target.message != null
    val outgoingPhoto get() = selected && media && !receiving
    val canEditPhoto get() = outgoingPhoto && sticker == null && edited == null && editor == null &&
        (bytes == null || bytes in 1L..MAX_PHOTO_EDIT.toLong())
    val canChooseSticker get() = outgoingPhoto && edited == null && editor == null && protection == null && target.imageProtection == null
    private val limit get() = when {
        sticker != null -> MAX_STICKER_BYTES
        protection != null -> MAX_PROTECTED_BYTES
        else -> MAX_ATTACHMENT_BYTES
    }
    val oversized get() = bytes?.let { it < 0 || it > limit } == true
    val canConfirm get() = selected && editor == null && !oversized && (folder != null || bytes != 0L) && (!receiving || status?.ready == true) &&
        (protection == null || outgoingPhoto) &&
        (sticker == null || canChooseSticker && validStickerLabel(sticker.label))

    fun editSticker(source: StickerDraft, label: String): AttachmentView {
        if (sticker == null || source.editor !== sticker.editor || !canChooseSticker ||
            busy || result != null || label.length > 80) return this
        return copy(sticker = sticker.copy(label = label))
    }
}

private data class FilePickerRequest(
    val target: AttachmentTarget, val media: Boolean, val uri: Uri? = null, val sharingAs: String? = null,
    val camera: CameraOutput? = null, val checkedSize: Deferred<Long?>? = null,
    val documents: List<Uri> = emptyList(), val invalidSelection: Boolean = false,
    val tree: Boolean = false, val packPicker: Boolean = false,
)

// The picker can lock the phone. Retain only a transient provider grant and
// its intended owner until the same account and device sign in again.
internal class AttachmentController(
    private val app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val identity: () -> PhoneIdentity?,
    private val changed: (MobileSession) -> Unit,
) {
    var view by mutableStateOf<AttachmentView?>(null, referentialEqualityPolicy())
        private set
    var copied by mutableLongStateOf(0L)
        private set
    var checkedStickers by mutableIntStateOf(0)
        private set
    val stickers = StickerLibrary(MessageAccess(io, session, changed))
    val voice = VoiceAudio(app)
    var video by mutableStateOf<VideoPlayback?>(null)
        private set
    private val updates = Channel<MobileSession>(Channel.CONFLATED)
    private var pending: FilePickerRequest? = null
    private var document: Uri? = null
    private var documents: List<Uri> = emptyList()
    private val cameraFiles get() = (app as MeshTalkApplication).cameraFiles
    private var captured: CameraOutput? = null
    private var work: Job? = null
    private var transfer: MobileTransfer? = null
    val availableForShare get() = view == null && pending == null

    init {
        scope.launch {
            for (owner in updates) {
                val page = view ?: continue
                if (!page.receiving) continue
                if (owner !== session() || page.busy && video == null || page.result != null || page.selected) continue
                val status = try {
                    withContext(io) { page.target.status(owner) }
                } catch (error: Exception) {
                    if (error is CancellationException) throw error
                    null
                }
                if (session() === owner && view === page) {
                    if (page.busy) {
                        if (status?.ready != true) video?.stop()
                        continue
                    }
                    if (status?.ready != true) voice.clear()
                    view = page.copy(voiceText = page.voiceText.takeIf { status?.ready == true },
                        status = status, preview = page.preview.takeIf { status?.ready == true },
                        film = page.film.takeIf { status?.ready == true },
                        canReplay = page.canReplay && status?.ready == true,
                        photoText = page.photoText.takeIf { status?.ready == true },
                        qrText = page.qrText.takeIf { status?.ready == true },
                        error = if (status == null) R.string.file_unavailable else null)
                }
            }
        }
    }

    // Native callbacks only wake a selected card. Never refresh the full inbox for a chunk.
    fun filesChanged(owner: MobileSession) {
        if (view?.target?.favorite == null) updates.trySend(owner)
    }

    fun favoritesChanged(owner: MobileSession) {
        if (view?.target?.favorite != null) updates.trySend(owner)
    }

    fun openFavorite(selection: FavoriteAttachmentRef, card: FileCard, label: String) {
        val me = identity() ?: return
        val owner = session() ?: return
        if (!availableForShare) return
        show(AttachmentTarget(me.accountId, me.deviceId, selection.version.id, label,
            selection.messageId, card, favorite = selection), owner)
    }

    fun saveSticker() = perform { owner, page ->
        val target = page.target
        check(target.favorite == null && page.status?.ready == true && !page.selected &&
            target.card?.sticker != null && target.card.favoritable)
        withContext(io) { owner.saveChatSticker(target.conversation, checkNotNull(target.message)) }
        page.copy(stickerSaved = true)
    }

    fun showPacks() {
        val page = view ?: return
        if (!page.canUsePacks || page.busy || pending != null ||
            voice.take != null || voice.stage != VoiceStage.Idle) return
        view = page.copy(packs = true, error = null)
    }

    fun leavePack() {
        val page = view ?: return
        if (page.busy || !page.packs) return
        page.pack?.handle?.close()
        view = page.copy(packs = page.pack != null, pack = null, error = null)
    }

    fun openPack(id: String) = loadPack(null, id)

    private fun loadPack(uri: Uri?, id: String?) = perform { owner, page ->
        check(page.packs && page.pack == null && page.canUsePacks)
        var opened: MobileStickerPack? = null
        try {
            val input = uri?.let {
                withContext(Dispatchers.IO) { readDocumentBytes(app.contentResolver, it, MAX_PACK_BYTES) }
            }
            // Keep the handle reachable across a cancelled dispatcher return.
            withContext(io) {
                opened = if (input != null) owner.reviewStickerPack(input)
                    else owner.openStickerPack(checkNotNull(id))
            }
            val handle = checkNotNull(opened)
            currentCoroutineContext().ensureActive()
            check(owner === session() && page === view)
            page.copy(pack = PackSelection(handle, handle.details(), input != null)).also { opened = null }
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            page.copy(error = R.string.pack_error)
        } finally {
            opened?.close()
        }
    }

    fun applyPack(selected: PackSelection) = perform { owner, page ->
        check(page.packs && page.canUsePacks && page.pack === selected)
        try {
            val handle = selected.handle
            if (selected.review) {
                // Decode at most one image between cancellation points.
                checkedStickers = 0
                repeat(selected.info.count.toInt()) { index ->
                    currentCoroutineContext().ensureActive()
                    withContext(Dispatchers.Default) { handle.checkMember(index.toUInt()) }
                    check(owner === session() && view === page)
                    checkedStickers = index + 1
                }
                currentCoroutineContext().ensureActive()
                check(owner === session() && page === view)
                withContext(io) { owner.installStickerPack(handle) }
            } else {
                withContext(io) { owner.removeStickerPack(handle) }
            }
            if (session() === owner) changed(owner)
            page.copy(pack = null)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            page.copy(pack = null, error = R.string.pack_error)
        } finally {
            if (view === page) checkedStickers = 0
            selected.handle.close()
        }
    }

    fun sendPackSticker(target: AttachmentTarget, selected: PackSelection, index: UInt) {
        if (view?.pack !== selected || selected.review) return
        sendArtwork(target) { it.beginPackSticker(target.conversation, selected.handle, index) }
    }

    fun sendSticker(target: AttachmentTarget, item: SavedStickerRef) =
        sendArtwork(target) { it.beginSavedSticker(target.conversation, item) }

    private fun sendArtwork(target: AttachmentTarget, open: (MobileSession) -> MobileTransfer) = perform { owner, page ->
        check(target === page.target && !page.receiving && !page.selected && target.imageProtection == null &&
            page.protection == null && voice.take == null && voice.stage == VoiceStage.Idle)
        useTransfer({ open(owner) }) { handle ->
            val status = try {
                withContext(io) { owner.submitFile(handle) }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                return@useTransfer page.copy(result = R.string.file_interrupted)
            }
            if (owner === session()) changed(owner)
            page.copy(result = admissionReceipt(status))
        }
    }

    private fun admissionReceipt(status: GroupStatus?) = when {
        status == null || status.state == OperationState.COMMITTED -> R.string.file_queued
        status.state == OperationState.REJECTED || status.state == OperationState.CANCELLED ->
            R.string.file_not_sent
        else -> R.string.file_group_pending
    }

    fun saveToDrive() = perform { owner, page ->
        check(page.receiving && !page.selected && page.target.favorite == null && page.status?.ready == true)
        withContext(io) { owner.saveAttachmentToDrive(page.target.conversation, checkNotNull(page.target.message)) }
        page.copy(savedToDrive = true)
    }

    fun saveFavorite() = perform { owner, page ->
        check(page.receiving && !page.selected && page.target.favorite == null && page.status?.ready == true)
        withContext(io) { owner.favoriteAttachment(page.target.conversation, checkNotNull(page.target.message)) }
        if (session() === owner) changed(owner)
        page.copy(savedFavorite = true)
    }

    fun retainFavorite() = perform { owner, page ->
        val item = checkNotNull(page.target.favorite)
        withContext(io) {
            owner.retainFavoriteAttachment(item)
            page.copy(status = page.target.status(owner))
        }
    }

    fun open(conversation: String, label: String, row: Message? = null, imageProtection: Protection? = null) {
        if (row != null && imageProtection != null) return
        val me = identity() ?: return
        val owner = session() ?: return
        if (view != null || pending != null || row != null && row.attachment == null) return
        show(AttachmentTarget(me.accountId, me.deviceId, conversation, label,
            row?.id, row?.attachment, imageProtection), owner)
    }

    fun openTransfer(source: String, label: String, id: String, card: FileCard): Boolean {
        val me = identity() ?: return false
        val owner = session() ?: return false
        if (view != null || pending != null) return false
        show(AttachmentTarget(me.accountId, me.deviceId, source, label, id, card), owner)
        return true
    }

    private fun show(target: AttachmentTarget, owner: MobileSession) {
        view = AttachmentView(target)
        if (target.message != null) updates.trySend(owner)
    }

    fun startEdit() = perform { _, page ->
        val source = checkNotNull(document)
        check(page.canEditPhoto)
        try {
            val bytes = withContext(Dispatchers.IO) {
                if (page.sharingAs != null) check(hasReadGrant(app, source))
                AvatarImage.readBytes(app.contentResolver, source, MAX_PHOTO_EDIT)
            }
            val image = withContext(Dispatchers.Default) { AvatarImage.photoBitmap(bytes) }
            page.copy(editor = image)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            page.copy(error = R.string.photo_failed)
        }
    }

    fun cancelEdit(page: AttachmentView) {
        if (view === page && !page.busy && page.editor != null) view = page.copy(editor = null)
    }

    fun applyEdit(edit: PhotoEdit) = perform { _, page ->
        check(page.outgoingPhoto && edit.source === page.editor && page.sticker == null)
        try {
            val photo = withContext(Dispatchers.Default) { edit.finish() }
            page.copy(editor = null, edited = photo, name = "edited.jpg", bytes = photo.bytes.size.toLong())
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            page.copy(error = R.string.photo_failed)
        }
    }

    fun protect(page: AttachmentView, mode: Protection?) {
        if (view === page && page.outgoingPhoto && !page.busy && page.result == null && page.sticker == null) {
            view = page.copy(protection = mode)
        }
    }

    fun sticker(page: AttachmentView, enabled: Boolean) {
        if (view === page && page.canChooseSticker && !page.busy && page.result == null) {
            view = page.copy(sticker = if (enabled) StickerDraft() else null)
        }
    }

    fun editSticker(source: StickerDraft, label: String) {
        view = view?.editSticker(source, label)
    }

    // One visible row at a time. Don't enqueue all visible images on the
    // session dispatcher while lock or a user action is waiting.
    private val artwork = Mutex()

    suspend fun stickerPreview(conversation: String, id: String): Bitmap? {
        val owner = session() ?: return null
        return try {
            artwork.withLock {
                if (session() !== owner) return null
                val bytes = withContext(io) { owner.attachmentPreview(conversation, id) }
                val image = withContext(Dispatchers.Default) { AvatarImage.preview(bytes) }
                image.takeIf { session() === owner }
            }
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            // Missing or declined artwork keeps its semantic fallback.
            null
        }
    }

    fun pick(media: Boolean, tree: Boolean = false, packPicker: Boolean = false, launch: () -> Unit) {
        val page = view ?: return
        if (page.busy || pending != null || page.receiving && page.status?.ready != true) return
        if (voice.take != null || voice.stage != VoiceStage.Idle) return
        if (!media && page.target.imageProtection != null) return
        if (tree && (media || page.receiving || page.selected)) return
        if (packPicker != page.packs || packPicker && (tree || media || !page.canUsePacks || page.pack != null)) return
        pending = FilePickerRequest(page.target, media, tree = tree, packPicker = packPicker)
        try {
            launch()
        } catch (_: RuntimeException) {
            pending = null
            view = page.copy(error = R.string.file_provider_error)
        }
    }

    fun capture(target: AttachmentTarget, kind: CaptureKind, granted: Boolean, launch: (CaptureKind, Uri) -> Unit) {
        val page = view ?: return
        val owner = session() ?: return
        if (!page.canCapture(target) || pending != null || identity()?.let(target::matches) != true ||
            voice.take != null || voice.stage != VoiceStage.Idle) return
        if (!granted) {
            view = page.copy(error = R.string.camera_denied)
            return
        }
        val waiting = page.copy(busy = true, error = null)
        view = waiting
        work = scope.launch {
            var output: CameraOutput? = null
            var launched = false
            try {
                // Assign ownership before cancellation can discard a newly
                // created URI. A closed picker never launches the camera.
                withContext(NonCancellable) { output = cameraFiles.create(kind) }
                ensureActive()
                if (view !== waiting || session() !== owner) return@launch
                val file = checkNotNull(output)
                pending = FilePickerRequest(target, kind.media, camera = file)
                launch(kind, file.uri)
                launched = true
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                if (view === waiting) view = page.copy(error = R.string.camera_unavailable)
            } finally {
                if (!launched) {
                    if (pending?.camera === output && output != null) pending = null
                    output?.let { cameraFiles.discard(it) }
                }
                if (view === waiting) view = page
            }
        }
    }

    fun captured(kind: CaptureKind, saved: Boolean) {
        val request = pending ?: return
        val output = request.camera ?: return
        if (output.kind != kind || request.checkedSize != null) return
        if (!saved) {
            pending = null
            cameraFiles.discard(output)
            return
        }
        pending = request.copy(uri = output.uri, checkedSize = cameraFiles.finish(output))
        resumePicker()
    }

    fun receiveFolder(uri: Uri?) {
        val request = pending ?: return
        if (!request.tree || request.uri != null) return
        pending = uri?.let { request.copy(uri = it) }
        resumePicker()
    }

    fun receiveDocuments(input: List<Uri>) {
        val request = pending ?: return
        if (request.packPicker || request.tree || request.media || request.camera != null || request.target.message != null ||
            request.target.imageProtection != null || request.uri != null || request.invalidSelection) return
        pending = when {
            input.isEmpty() -> null
            !validSelection(input) { it.scheme == ContentResolver.SCHEME_CONTENT && !it.authority.isNullOrBlank() } ->
                request.copy(invalidSelection = true)
            input.size == 1 -> request.copy(uri = input.single())
            else -> request.copy(uri = input.first(), documents = input.toList())
        }
        resumePicker()
    }

    fun receive(uri: Uri?, packPicker: Boolean = false) {
        val request = pending ?: return
        if (request.packPicker != packPicker || request.tree || request.camera != null) return
        pending = if (uri?.scheme == ContentResolver.SCHEME_CONTENT) request.copy(uri = uri) else null
        resumePicker()
    }

    fun receiveShare(target: AttachmentTarget, input: ShareInput.Document): Boolean {
        val me = identity() ?: return false
        if (!availableForShare || session() == null || target.message != null || !target.matches(me)) return false
        val sources = input.sources
        pending = FilePickerRequest(target, input.photo, sources.first(), me.displayName,
            documents = if (sources.size > 1) sources else emptyList())
        resumePicker()
        return true
    }

    fun resumePicker() {
        val request = pending ?: return
        val me = identity() ?: return
        val owner = session()
        // Unlock can precede the external result. Retire a foreign request
        // now so switching back cannot revive it or keep the picker busy.
        if (!request.target.matches(me) || owner == null) {
            pending = null
            request.camera?.let { cameraFiles.discard(it) }
            return
        }
        if (request.invalidSelection) {
            pending = null
            view = AttachmentView(request.target, error = R.string.file_selection_limit)
            return
        }
        val uri = request.uri ?: return
        pending = null
        if (request.packPicker) {
            view = AttachmentView(request.target, packs = true)
            loadPack(uri, null)
            return
        }
        captured = request.camera
        documents = request.documents
        document = uri.takeIf { request.documents.isEmpty() }
        val waiting = AttachmentView(request.target, selected = true, media = request.media,
            busy = true, sharingAs = request.sharingAs)
        view = waiting
        work = scope.launch {
            try {
                val page = if (waiting.receiving) {
                    val status = withContext(io) {
                        request.target.status(owner)
                    }
                    check(status.ready)
                    waiting.copy(status = status)
                } else if (request.camera != null) {
                    val size = request.checkedSize?.await()
                    if (size == null) waiting.copy(selected = false, error = R.string.camera_invalid)
                    else waiting.copy(name = request.camera.kind.filename, bytes = size)
                } else if (request.tree) {
                    val plan = withContext(Dispatchers.IO) { app.contentResolver.inspectTree(uri) }
                    waiting.copy(folder = plan, name = plan.root.name, bytes = plan.bytes)
                } else if (request.documents.isNotEmpty()) {
                    val entries = withContext(Dispatchers.IO) {
                        if (request.sharingAs != null) check(request.documents.all { hasReadGrant(app, it) })
                        request.documents.map {
                            ensureActive()
                            if (request.sharingAs != null) check(hasReadGrant(app, it))
                            app.contentResolver.describeDocument(it)
                        }
                    }
                    waiting.copy(batch = FileBatch(entries))
                } else {
                    val info = withContext(Dispatchers.IO) {
                        if (request.sharingAs != null) check(hasReadGrant(app, uri))
                        app.contentResolver.describeDocument(uri)
                    }
                    waiting.copy(name = info.name, bytes = info.bytes)
                }
                if (session() === owner && view === waiting) view = page.copy(busy = false)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (view === waiting) documents = emptyList()
                if (view === waiting) view = if (request.sharingAs != null) {
                    waiting.copy(busy = false, selected = false, result = R.string.share_unavailable)
                } else waiting.copy(busy = false, selected = false,
                    error = if (request.tree) R.string.folder_unavailable else R.string.file_provider_error)
            }
        }
    }

    fun receiveAction(action: ReceiveAction) = perform { owner, page ->
        val status = page.status ?: return@perform page
        if (page.target.favorite != null || action !in status.receiveActions(page.oversized)) return@perform page
        val source = page.target.conversation
        val id = checkNotNull(page.target.message)
        withContext(io) {
            when (action) {
                ReceiveAction.Receive, ReceiveAction.Resume -> owner.decideFile(source, id, true)
                ReceiveAction.Decline -> owner.decideFile(source, id, false)
                ReceiveAction.Pause -> owner.pauseFile(source, id)
            }
            page.copy(status = owner.attachmentStatus(source, id))
        }
    }

    fun preview() = perform { owner, page ->
        val bytes = withContext(io) { page.target.preview(owner) }
        val image = withContext(Dispatchers.Default) { AvatarImage.preview(bytes) }
        val film = if (page.target.card?.sticker != null) StickerFilm.read(bytes) else null
        if (!withContext(io) { page.target.status(owner).ready }) {
            return@perform page.copy(status = null, preview = null, film = null, canReplay = false,
                error = R.string.file_unavailable)
        }
        page.copy(preview = image, film = film, canReplay = film != null)
    }

    fun stopSticker(film: StickerFilm) {
        val page = view ?: return
        if (page.film === film) view = page.copy(film = null)
    }

    fun readQr() = readPhoto(null)
    fun readText(language: OcrLanguage) = readPhoto(language)

    private fun readPhoto(language: OcrLanguage?) = perform { owner, page ->
        val target = page.target
        val card = checkNotNull(target.card)
        val id = checkNotNull(target.message)
        check(page.preview != null && page.status?.ready == true && card.media &&
            card.forwardable && card.sticker == null && card.mime.startsWith("image/"))
        val bytes = withContext(io) { owner.attachmentPreview(target.conversation, id) }
        val result = if (language == null) withContext(Dispatchers.Default) { AvatarImage.readQr(bytes) }
        else withContext(Dispatchers.IO) { ImageText.recognize(app, bytes, language) }
        val allowed = withContext(io) { owner.attachmentStatus(target.conversation, id).ready }
        when {
            !allowed -> page.copy(status = null, preview = null, qrText = null, photoText = null,
                error = R.string.file_unavailable)
            language != null -> page.copy(photoText = result, qrText = null,
                error = if (result == null) R.string.image_read_empty else null)
            else -> page.copy(qrText = result, photoText = null,
                error = if (result == null) R.string.image_qr_empty else null)
        }
    }

    fun refresh() { session()?.let { updates.trySend(it) } }

    fun microphone(target: AttachmentTarget, granted: Boolean) {
        val page = view ?: return
        if (page.target !== target || page.busy || page.result != null || page.receiving || page.selected ||
            pending != null || session() == null || identity()?.let(target::matches) != true) return
        if (granted) voice.record() else voice.permissionDenied()
    }

    fun playVideo() = perform { owner, page ->
        val card = checkNotNull(page.target.card)
        check(page.status?.ready == true && card.previewableVideo() && !page.selected)
        useTransfer({
            page.target.export(owner)
        }) { handle ->
            val valid = withContext(Dispatchers.IO) { card.matchesVideo(handle.readRange(0uL, 12u)) }
            if (!valid) return@useTransfer page.copy(error = R.string.video_error)
            val playback = VideoPlayback(app, AttachmentVideoSource(handle, card.size.toLong()))
            video = playback
            filesChanged(owner)
            try {
                if (playback.awaitRelease()) page else page.copy(error = R.string.video_error)
            } finally {
                playback.stop()
                if (video === playback) video = null
                withContext(NonCancellable) { playback.awaitRelease() }
            }
        }
    }

    fun playVoice() = perform { owner, page ->
        val card = checkNotNull(page.target.card)
        check(page.status?.ready == true && card.voiceSeconds() != null && !page.selected)
        val (clip, caption) = useTransfer({
            page.target.export(owner)
        }) { handle ->
            withContext(Dispatchers.IO) {
                val data = ByteArray(card.size.toInt())
                var position = 0
                while (true) {
                    currentCoroutineContext().ensureActive()
                    val chunk = handle.readChunk()
                    if (chunk.isEmpty()) break
                    check(chunk.size <= data.size - position)
                    chunk.copyInto(data, position)
                    position += chunk.size
                }
                check(position == data.size)
                VoiceClip.received(card, data) to voiceCaption(data, card.mime)
            }
        }
        if (owner === session() && view === page) voice.play(clip)
        page.copy(voiceText = caption)
    }

    suspend fun sendSketch(sketch: CallSketch, image: EditedPhoto): Int {
        val owner = checkNotNull(session())
        val me = checkNotNull(identity())
        check(availableForShare && transfer == null)
        val target = AttachmentTarget(me.accountId, me.deviceId, sketch.account, sketch.name)
        val page = AttachmentView(target, selected = true, media = true, edited = image,
            name = "Mesh-Talk-Whiteboard.png", bytes = image.bytes.size.toLong())
        return checkNotNull(transferOne(owner, page, null, null).result)
    }

    fun confirm() = submit(null)

    fun sendVoice() {
        val take = voice.take ?: return
        if (voice.canSend) submit(take)
    }

    private fun submit(take: VoiceClip?) = perform { owner, page ->
        val batch = page.batch
        if (batch == null) return@perform transferOne(owner, page, document, take)
        check(take == null && !page.media && !page.receiving && page.protection == null)
        val sources = documents
        batch.send { slot, info ->
            check(view === page && session() === owner && identity()?.let(page.target::matches) == true)
            copied = 0
            val uri = sources[slot]
            // Metadata and a transient grant can change while paused.
            check(withContext(Dispatchers.IO) {
                if (page.sharingAs != null) check(hasReadGrant(app, uri))
                app.contentResolver.describeDocument(uri)
            } == info)
            val item = page.copy(batch = null, name = info.name, bytes = info.bytes)
            checkNotNull(transferOne(owner, item, uri, null).result)
        }
        page
    }

    private suspend fun transferOne(
        owner: MobileSession, page: AttachmentView, selectedUri: Uri?, take: VoiceClip?,
    ): AttachmentView {
        val uri = if (take == null) {
            check(page.canConfirm)
            if (page.edited == null || page.sharingAs != null) checkNotNull(selectedUri) else null
        } else {
            check(!page.receiving && !page.selected && page.protection == null &&
                voice.take === take && voice.canSend)
            null
        }
        val caption = voice.caption
        val audio = take?.let { withContext(Dispatchers.Default) { it.withCaption(caption) } }
        val sticker = page.sticker?.label?.let { label ->
            try {
                withContext(Dispatchers.IO) {
                    val source = checkNotNull(uri)
                    if (page.sharingAs != null) check(hasReadGrant(app, source))
                    val bytes = AvatarImage.readBytes(app.contentResolver, source, MAX_STICKER_BYTES.toInt())
                    stickerName(bytes, stickerMime(bytes), label) to bytes
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                return page.copy(error = R.string.sticker_limit)
            }
        }
        val edited = page.edited
        if (edited != null) {
            check(page.outgoingPhoto && sticker == null && take == null)
            if (page.sharingAs != null) withContext(Dispatchers.IO) {
                check(hasReadGrant(app, checkNotNull(uri)))
            }
        }
        val payload = edited?.bytes ?: sticker?.second ?: audio
        return useTransfer({
            if (page.receiving) {
                page.target.export(owner)
            } else if (page.folder != null) {
                check(!page.media && page.protection == null && take == null)
                owner.beginFolder(page.target.conversation, page.folder.root.name, page.folder.entries.size.toUInt())
            } else if (page.protection != null) {
                check(page.outgoingPhoto)
                owner.beginProtectedImage(page.target.conversation, checkNotNull(page.name), page.protection)
            } else {
                owner.beginFile(page.target.conversation, sticker?.first ?: take?.name ?: checkNotNull(page.name), take != null || page.media)
            }
        }) { handle ->
            val count = withContext(Dispatchers.IO) {
                if (payload != null) {
                    var position = 0
                    while (position < payload.size) {
                        currentCoroutineContext().ensureActive()
                        val end = minOf(payload.size, position + ATTACHMENT_CHUNK)
                        handle.writeChunk(payload.copyOfRange(position, end))
                        position = end
                    }
                    position.toLong()
                } else if (page.folder != null) {
                    app.contentResolver.copyFolder(checkNotNull(uri), page.folder, handle) { bytes ->
                        withContext(Dispatchers.Main) { if (view?.target === page.target) copied = bytes }
                    }
                } else {
                    if (page.sharingAs != null) check(hasReadGrant(app, checkNotNull(uri)))
                    copyDocument(app.contentResolver, checkNotNull(uri), handle, page.receiving) { bytes ->
                        withContext(Dispatchers.Main) { if (view?.target === page.target) copied = bytes }
                    }
                }
            }
            check(page.bytes == null || page.bytes == count)
            val status = try {
                if (page.receiving) null else withContext(io) { owner.submitFile(handle) }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                // A lost acknowledgement is not evidence that sending failed.
                if (take != null && voice.take === take) voice.clear()
                return@useTransfer page.copy(result = R.string.file_interrupted)
            }
            if (owner === session() && !page.receiving) changed(owner)
            val receipt = if (page.receiving) R.string.file_saved else admissionReceipt(status)
            if (take != null && voice.take === take) voice.clear()
            page.copy(result = receipt, bytes = count)
        }
    }

    private suspend fun <T> useTransfer(open: () -> MobileTransfer, action: suspend (MobileTransfer) -> T): T {
        var opened: MobileTransfer? = null
        try {
            withContext(io + NonCancellable) { opened = open() }
            currentCoroutineContext().ensureActive()
            val handle = checkNotNull(opened)
            transfer = handle
            return action(handle)
        } finally {
            if (transfer === opened) transfer = null
            opened?.let { withContext(io + NonCancellable) { it.cancel(); it.close() } }
        }
    }

    private fun perform(action: suspend (MobileSession, AttachmentView) -> AttachmentView) {
        val page = view?.takeIf { !it.busy && it.result == null }?.copy(film = null) ?: return
        val owner = session() ?: return
        val waiting = page.copy(busy = true, error = null)
        view = waiting
        copied = 0
        work = scope.launch {
            try {
                val result = action(owner, waiting)
                if (view === waiting && session() === owner) {
                    view = result.copy(busy = false)
                    // A final chunk may arrive during a consent change.
                    if (result.receiving && !result.selected && result.error == null) updates.trySend(owner)
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (view === waiting && owner === session()) {
                    view = if (page.selected) page.copy(result = R.string.file_interrupted)
                    else page.copy(error = R.string.file_unavailable)
                }
            }
        }
    }

    fun close() {
        video?.stop()
        video = null
        voice.clear()
        checkedStickers = 0
        view?.pack?.handle?.close()
        view = null
        document = null
        documents = emptyList()
        captured?.let { cameraFiles.discard(it) }
        captured = null
        transfer?.cancel()
        transfer = null
        work?.cancel()
        work = null
        copied = 0
    }

    fun clear() {
        close()
        pending?.camera?.let { cameraFiles.discard(it) }
        pending = null
        updates.close()
    }
}

internal suspend fun copyDocument(
    resolver: ContentResolver, uri: Uri, handle: MobileTransfer, exporting: Boolean,
    progress: suspend (Long) -> Unit,
): Long {
    currentCoroutineContext().ensureActive()
    var copied = 0L
    var reported = 0L
    suspend fun advance(bytes: Int) {
        copied += bytes
        if (copied - reported >= 1024 * 1024) {
            reported = copied
            progress(copied)
        }
    }
    if (exporting) {
        checkNotNull(resolver.openOutputStream(uri, "wt")).use { out ->
            while (true) {
                currentCoroutineContext().ensureActive()
                val data = handle.readChunk()
                if (data.isEmpty()) break
                currentCoroutineContext().ensureActive()
                out.write(data)
                advance(data.size)
            }
        }
    } else {
        checkNotNull(resolver.openInputStream(uri)).use { input ->
            val buffer = ByteArray(ATTACHMENT_CHUNK)
            while (true) {
                currentCoroutineContext().ensureActive()
                val n = input.read(buffer)
                if (n < 0) break
                check(n > 0 && copied + n <= MAX_ATTACHMENT_BYTES)
                currentCoroutineContext().ensureActive()
                handle.writeChunk(if (n == buffer.size) buffer else buffer.copyOf(n))
                advance(n)
            }
        }
    }
    return copied
}

internal suspend fun readDocumentBytes(resolver: ContentResolver, uri: Uri, limit: Int): ByteArray {
    require(uri.scheme == ContentResolver.SCHEME_CONTENT && limit in 1..MAX_PACK_BYTES)
    val bytes = checkNotNull(resolver.openInputStream(uri)).use { input ->
        val output = ByteArrayOutputStream()
        val buffer = ByteArray(32 * 1024)
        while (true) {
            coroutineContext.ensureActive()
            val count = input.read(buffer)
            if (count < 0) break
            require(count > 0 && output.size() + count <= limit)
            output.write(buffer, 0, count)
        }
        output.toByteArray()
    }
    coroutineContext.ensureActive()
    return bytes
}
