package org.octopusgarage.meshtalk

import android.app.Application
import android.content.ContentResolver
import android.graphics.Bitmap
import android.net.Uri
import android.provider.OpenableColumns
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import kotlinx.coroutines.channels.Channel
import uniffi.mesh_talk_mobile.*

internal const val MAX_ATTACHMENT_BYTES = 128L * 1024 * 1024
private const val MAX_PROTECTED_BYTES = 16L * 1024 * 1024
internal const val ATTACHMENT_CHUNK = 256 * 1024

internal fun documentName(raw: String?): String {
    val name = raw.orEmpty().substringAfterLast('/').substringAfterLast('\\')
        .filterNot { it.isISOControl() || it in '\u202a'..'\u202e' || it in '\u2066'..'\u2069' }
        .trim().trimEnd('.')
    return name.takeIf { it.isNotEmpty() && it.length <= 255 && it.encodeToByteArray().size <= 255 }
        ?: "attachment"
}

internal data class AttachmentTarget(
    val account: String, val device: String, val conversation: String, val label: String,
    val message: String? = null, val card: FileCard? = null,
    val imageProtection: Protection? = null,
) {
    fun matches(identity: PhoneIdentity) = identity.accountId == account && identity.deviceId == device
}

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
    val voiceText: String? = null,
    val sharingAs: String? = null,
    val protection: Protection? = target.imageProtection,
) {
    val receiving get() = target.message != null
    val outgoingPhoto get() = selected && media && !receiving
    private val limit get() = if (protection == null) MAX_ATTACHMENT_BYTES else MAX_PROTECTED_BYTES
    val oversized get() = bytes?.let { it < 0 || it > limit } == true
    val canConfirm get() = selected && !oversized && bytes != 0L && (!receiving || status?.ready == true) &&
        (protection == null || outgoingPhoto)
}

private data class FilePickerRequest(
    val target: AttachmentTarget, val media: Boolean, val uri: Uri? = null, val sharingAs: String? = null,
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
    val voice = VoiceAudio(app)
    private val updates = Channel<MobileSession>(Channel.CONFLATED)
    private var pending: FilePickerRequest? = null
    private var document: Uri? = null
    private var work: Job? = null
    private var transfer: MobileTransfer? = null
    val availableForShare get() = view == null && pending == null

    init {
        scope.launch {
            for (owner in updates) {
                val page = view ?: continue
                val id = page.target.message ?: continue
                if (owner !== session() || page.busy || page.result != null || page.selected) continue
                val status = try {
                    withContext(io) { owner.attachmentStatus(page.target.conversation, id) }
                } catch (error: Exception) {
                    if (error is CancellationException) throw error
                    null
                }
                if (session() === owner && view === page) {
                    if (status?.ready != true) voice.clear()
                    view = page.copy(voiceText = page.voiceText.takeIf { status?.ready == true },
                        status = status, preview = page.preview.takeIf { status?.ready == true },
                        error = if (status == null) R.string.file_unavailable else null)
                }
            }
        }
    }

    // Native callbacks only wake a selected card. Never refresh the full inbox for a chunk.
    fun filesChanged(owner: MobileSession) { updates.trySend(owner) }

    fun open(conversation: String, label: String, row: Message? = null, imageProtection: Protection? = null) {
        if (row != null && imageProtection != null) return
        val me = identity() ?: return
        val owner = session() ?: return
        if (view != null || pending != null || row != null && row.attachment == null) return
        view = AttachmentView(AttachmentTarget(me.accountId, me.deviceId, conversation, label,
            row?.id, row?.attachment, imageProtection))
        if (row != null) filesChanged(owner)
    }

    fun protect(page: AttachmentView, mode: Protection?) {
        if (view === page && page.outgoingPhoto && !page.busy && page.result == null) {
            view = page.copy(protection = mode)
        }
    }

    fun pick(media: Boolean, launch: () -> Unit) {
        val page = view ?: return
        if (page.busy || pending != null || page.receiving && page.status?.ready != true) return
        if (voice.take != null || voice.stage != VoiceStage.Idle) return
        if (!media && page.target.imageProtection != null) return
        pending = FilePickerRequest(page.target, media)
        try {
            launch()
        } catch (_: RuntimeException) {
            pending = null
            view = page.copy(error = R.string.file_provider_error)
        }
    }

    fun receive(uri: Uri?) {
        val request = pending ?: return
        pending = if (uri?.scheme == ContentResolver.SCHEME_CONTENT) request.copy(uri = uri) else null
        resumePicker()
    }

    fun receiveShare(target: AttachmentTarget, input: ShareInput.Document): Boolean {
        val me = identity() ?: return false
        if (!availableForShare || session() == null || target.message != null || !target.matches(me)) return false
        pending = FilePickerRequest(target, input.photo, input.uri, me.displayName)
        resumePicker()
        return true
    }

    fun resumePicker() {
        val request = pending ?: return
        val uri = request.uri ?: return
        val me = identity() ?: return
        pending = null
        if (!request.target.matches(me)) return
        val owner = session() ?: return
        document = uri
        val waiting = AttachmentView(request.target, selected = true, media = request.media,
            busy = true, sharingAs = request.sharingAs)
        view = waiting
        work = scope.launch {
            try {
                val page = if (waiting.receiving) {
                    val status = withContext(io) {
                        owner.attachmentStatus(request.target.conversation, checkNotNull(request.target.message))
                    }
                    check(status.ready)
                    waiting.copy(status = status)
                } else {
                    val (name, size) = withContext(Dispatchers.IO) {
                        if (request.sharingAs != null) check(hasReadGrant(app, uri))
                        val fields = arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)
                        app.contentResolver.query(uri, fields, null, null, null)?.use { data ->
                            if (!data.moveToFirst()) return@use null
                            val title = data.getColumnIndex(fields[0])
                            val length = data.getColumnIndex(fields[1])
                            documentName(if (title >= 0) data.getString(title) else null) to
                                if (length < 0 || data.isNull(length)) null else data.getLong(length)
                        } ?: ("attachment" to null)
                    }
                    waiting.copy(name = name, bytes = size)
                }
                if (session() === owner && view === waiting) view = page.copy(busy = false)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (view === waiting) view = if (request.sharingAs != null) {
                    waiting.copy(busy = false, selected = false, result = R.string.share_unavailable)
                } else waiting.copy(busy = false, selected = false, error = R.string.file_provider_error)
            }
        }
    }

    fun decide(accept: Boolean) = perform { owner, page ->
        withContext(io) {
            owner.decideFile(page.target.conversation, checkNotNull(page.target.message), accept)
            page.copy(status = owner.attachmentStatus(page.target.conversation, page.target.message))
        }
    }

    fun preview() = perform { owner, page ->
        val bytes = withContext(io) { owner.attachmentPreview(page.target.conversation,
            checkNotNull(page.target.message)) }
        val image = withContext(Dispatchers.Default) { AvatarImage.preview(bytes) }
        page.copy(preview = image)
    }

    fun refresh() { session()?.let(::filesChanged) }

    fun microphone(target: AttachmentTarget, granted: Boolean) {
        val page = view ?: return
        if (page.target !== target || page.busy || page.result != null || page.receiving || page.selected ||
            pending != null || session() == null || identity()?.let(target::matches) != true) return
        if (granted) voice.record() else voice.permissionDenied()
    }

    fun playVoice() = perform { owner, page ->
        val card = checkNotNull(page.target.card)
        check(page.status?.ready == true && card.voiceSeconds() != null && !page.selected)
        val (clip, caption) = useTransfer({
            owner.exportFile(page.target.conversation, checkNotNull(page.target.message))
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

    fun confirm() = submit(null)

    fun sendVoice() {
        val take = voice.take ?: return
        if (voice.stage == VoiceStage.Idle) submit(take)
    }

    private fun submit(take: VoiceClip?) = perform { owner, page ->
        val uri = if (take == null) {
            check(page.canConfirm)
            checkNotNull(document)
        } else {
            check(!page.receiving && !page.selected && page.protection == null &&
                voice.take === take && voice.stage == VoiceStage.Idle)
            null
        }
        val caption = voice.caption
        val audio = take?.let { withContext(Dispatchers.Default) { it.withCaption(caption) } }
        useTransfer({
            if (page.receiving) {
                owner.exportFile(page.target.conversation, checkNotNull(page.target.message))
            } else if (page.protection != null) {
                check(page.outgoingPhoto)
                owner.beginProtectedImage(page.target.conversation, checkNotNull(page.name), page.protection)
            } else {
                owner.beginFile(page.target.conversation, take?.name ?: checkNotNull(page.name), take != null || page.media)
            }
        }) { handle ->
            val count = withContext(Dispatchers.IO) {
                if (audio != null) {
                    var position = 0
                    while (position < audio.size) {
                        currentCoroutineContext().ensureActive()
                        val end = minOf(audio.size, position + ATTACHMENT_CHUNK)
                        handle.writeChunk(audio.copyOfRange(position, end))
                        position = end
                    }
                    position.toLong()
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
            val receipt = when {
                page.receiving -> R.string.file_saved
                status == null || status.state == OperationState.COMMITTED -> R.string.file_queued
                status.state == OperationState.REJECTED || status.state == OperationState.CANCELLED ->
                    R.string.file_not_sent
                else -> R.string.file_group_pending
            }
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
        val page = view?.takeIf { !it.busy && it.result == null } ?: return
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
                    if (result.receiving && !result.selected) filesChanged(owner)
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
        voice.clear()
        view = null
        document = null
        transfer?.cancel()
        transfer = null
        work?.cancel()
        work = null
        copied = 0
    }

    fun clear() {
        close()
        pending = null
        updates.close()
    }
}

private suspend fun copyDocument(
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
