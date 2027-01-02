package org.octopusgarage.meshtalk

import android.app.Application
import android.content.ContentResolver
import android.net.Uri
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.*

internal enum class DrivePicker { File, Folder, Export }

internal data class DriveLocation(
    val parent: String = "",
    val query: String = "",
    val offset: UInt = 0u,
    val trash: Boolean = false,
)

internal fun DriveItem.key() = DriveRevision(id, revision)

internal data class DriveReview(
    val uri: Uri,
    val document: DocumentInfo,
    val folder: FolderPlan? = null,
    val export: DriveItem? = null,
)

internal data class DriveView(
    val location: DriveLocation = DriveLocation(),
    val page: PersonalDrive? = null,
    val moving: DriveItem? = null,
    val pane: DrivePane? = null,
    val serving: Boolean = false,
    val review: DriveReview? = null,
    val busy: Boolean = false,
    val error: Int? = null,
    val notice: Int? = null,
)

// Launch and return may be separated by a lock. Keep only a transient URI
// and the reviewed device and location. A different login consumes neither.
private data class DriveRequest(
    val account: String,
    val device: String,
    val location: DriveLocation,
    val picker: DrivePicker,
    val export: DriveItem?,
    val uri: Uri? = null,
)

internal class DriveController(
    app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val identity: () -> PhoneIdentity?,
) {
    val sharing = DriveSharing(this, io)
    val account: String? get() = identity()?.accountId
    private val resolver = app.contentResolver
    var view by mutableStateOf<DriveView?>(null, referentialEqualityPolicy())
        private set
    var copied by mutableLongStateOf(0)
        private set
    private var request: DriveRequest? = null
    private var transfer: MobileTransfer? = null
    private var work: Job? = null

    fun open() {
        if (view != null || request != null || session() == null) return
        view = DriveView()
        browse(DriveLocation())
    }

    private suspend fun page(owner: MobileSession, location: DriveLocation): PersonalDrive =
        withContext(io) {
            owner.drivePage(location.parent, location.query, location.offset, location.trash)
        }

    internal fun run(
        problem: Int = R.string.drive_failed,
        action: suspend (MobileSession, DriveView) -> DriveView,
    ) {
        val before = view ?: return
        val owner = session() ?: return
        if (before.busy || request != null) return
        val waiting = before.copy(busy = true, error = null, notice = null)
        view = waiting
        copied = 0
        work = scope.launch {
            try {
                val result = action(owner, waiting)
                if (session() === owner && view === waiting) view = result.copy(busy = false)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                if (session() === owner && view === waiting) {
                    view = waiting.copy(busy = false, review = null, error = problem)
                }
            }
        }
    }

    fun browse(target: DriveLocation) = run { owner, state ->
        check(state.review == null)
        val result = page(owner, target)
        if (result.items.isEmpty() && target.offset != 0u) {
            val first = target.copy(offset = 0u)
            state.copy(location = first, page = page(owner, first))
        } else state.copy(location = target, page = result)
    }

    fun move(item: DriveItem?) {
        val current = view ?: return
        if (current.busy || current.review != null || request != null) return
        if (item != null && (current.location.trash || current.page?.items?.contains(item) != true)) return
        view = current.copy(moving = item, error = null, notice = null)
        if (item != null) browse(DriveLocation())
    }

    fun returnToFiles() = run { owner, state ->
        reloaded(owner, state, null)
    }

    fun edit(edit: DriveEdit) = run { owner, state ->
        check(state.review == null)
        withContext(io) { owner.driveChange(edit) }
        // A committed change must not become a retry if refreshing the
        // catalog fails or the last item on the current page disappears.
        reloaded(owner, state, R.string.drive_changed)
    }

    internal suspend fun reloaded(owner: MobileSession, state: DriveView, notice: Int?): DriveView {
        val target = state.location.copy(offset = 0u)
        val next = DriveView(location = target, notice = notice)
        return try {
            next.copy(page = page(owner, target))
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            next.copy(error = if (notice != null) R.string.drive_refresh_error else R.string.drive_failed)
        }
    }

    fun pick(picker: DrivePicker, item: DriveItem? = null, launch: () -> Unit) {
        val me = identity() ?: return
        val state = view ?: return
        if (state.busy || state.review != null || state.moving != null || request != null ||
            session() == null || state.location.trash || (picker == DrivePicker.Export) != (item != null)) return
        if (item != null && (item.folder || item.size > MAX_ATTACHMENT_BYTES.toULong() ||
                state.page?.items?.contains(item) != true)) return
        request = DriveRequest(me.accountId, me.deviceId, state.location, picker, item)
        try {
            launch()
        } catch (_: RuntimeException) {
            request = null
            view = state.copy(error = R.string.file_provider_error)
        }
    }

    fun receive(picker: DrivePicker, uri: Uri?) {
        val pending = request ?: return
        if (picker != pending.picker || pending.uri != null) return
        request = uri?.let { pending.copy(uri = it) }
        resumePicker()
    }

    fun resumePicker() {
        val pending = request ?: return
        val me = identity() ?: return
        if (pending.account != me.accountId || pending.device != me.deviceId || session() == null) {
            request = null
            return
        }
        val uri = pending.uri ?: return
        request = null
        view = DriveView(pending.location)
        run(R.string.drive_document_error) { owner, state ->
            val catalog = page(owner, pending.location)
            val review = try {
                withContext(Dispatchers.IO) { inspect(pending, uri, catalog) }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                // A rejected provider destination must not erase the page
                // or strand a retry behind a missing selection.
                return@run state.copy(page = catalog, error = R.string.drive_document_error)
            }
            state.copy(page = catalog, review = review)
        }
    }

    private suspend fun inspect(pending: DriveRequest, uri: Uri, catalog: PersonalDrive): DriveReview {
        check(uri.scheme == ContentResolver.SCHEME_CONTENT)
        val saved = pending.export
        if (saved != null) check(saved in catalog.items)
        if (pending.picker == DrivePicker.Folder) {
            val plan = resolver.inspectTree(uri)
            check(plan.entries.size <= 255)
            return DriveReview(uri, DocumentInfo(plan.root.name, plan.bytes), folder = plan)
        }
        val info = resolver.describeDocument(uri)
        if (saved != null) check(info.bytes == 0L)
        else check(info.bytes == null || info.bytes in 0..MAX_ATTACHMENT_BYTES)
        return DriveReview(uri, info, export = saved)
    }

    fun dismissReview() {
        val state = view ?: return
        if (!state.busy) view = state.copy(review = null)
    }

    fun confirm() = run(R.string.drive_document_error) { owner, state ->
        val selection = checkNotNull(state.review)
        val info = selection.document
        val tree = selection.folder
        val export = selection.export
        val parent = state.location.parent
        var opened: MobileTransfer? = null
        try {
            val handle = withContext(io) {
                when {
                    export != null -> owner.exportDriveItem(export.key())
                    tree != null -> owner.beginDriveFolder(parent, tree.root.name, tree.entries.size.toUInt())
                    else -> owner.beginDriveImport(parent, info.name, info.bytes?.toULong())
                }.also { opened = it }
            }
            transfer = handle
            val progress: suspend (Long) -> Unit = { bytes ->
                withContext(Dispatchers.Main.immediate) { if (view === state) copied = bytes }
            }
            withContext(Dispatchers.IO) {
                if (tree != null) resolver.copyFolder(selection.uri, tree, handle, progress)
                else {
                    check(resolver.describeDocument(selection.uri) == info)
                    val count = copyDocument(resolver, selection.uri, handle, export != null, progress)
                    if (export != null) check(count.toULong() == export.size)
                    else check(info.bytes == null || info.bytes == count)
                }
            }
            check(view === state && session() === owner)
            if (export == null) withContext(io) { owner.storeDriveUpload(handle) }
        } finally {
            if (transfer === opened) transfer = null
            withContext(NonCancellable + Dispatchers.IO) { opened?.close() }
        }
        reloaded(owner, state, if (export != null) R.string.file_saved else R.string.drive_saved)
    }

    fun close(forgetPicker: Boolean = false) {
        if (forgetPicker) request = null
        view = null
        sharing.cancel()
        transfer?.cancel()
        transfer = null
        work?.cancel()
        work = null
        copied = 0
    }
}
