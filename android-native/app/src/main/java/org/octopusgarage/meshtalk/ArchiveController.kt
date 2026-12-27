package org.octopusgarage.meshtalk

import android.app.Application
import android.content.ContentResolver
import android.net.Uri
import androidx.compose.runtime.*
import java.io.InputStream
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.ArchiveSummary
import uniffi.mesh_talk_mobile.MobileArchive
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.newArchiveKey

internal enum class ArchiveChoice { Export, Legacy, Restore }

internal data class ArchiveForm(
    val choice: ArchiveChoice,
    val key: String = "",
    val summary: ArchiveSummary? = null,
    val busy: Boolean = false,
    val problem: Int? = null,
    val terminal: Boolean = false,
) {
    val restoring get() = choice == ArchiveChoice.Restore
    val finished get() = !restoring && summary != null

    fun canExport(alias: String, password: String, challenge: String, saved: Boolean) =
        !restoring && !busy && !terminal && !finished && saved && key.length >= 8 &&
            key.takeLast(8).equals(challenge.trim(), ignoreCase = true) &&
            (choice == ArchiveChoice.Legacy || alias.isNotBlank()) && password.isNotBlank()

    override fun toString() = "ArchiveForm($choice)"
}

private const val BUFFER_SIZE = 256 * 1024

internal suspend fun verifyArchiveCopy(input: InputStream, next: () -> ByteArray): Boolean {
    val buffer = ByteArray(BUFFER_SIZE)
    while (true) {
        currentCoroutineContext().ensureActive()
        val expected = next()
        if (expected.isEmpty()) return input.read() == -1
        if (expected.size > buffer.size) return false
        var offset = 0
        while (offset < expected.size) {
            currentCoroutineContext().ensureActive()
            val count = input.read(buffer, offset, expected.size - offset)
            if (count <= 0) return false
            offset += count
        }
        if (expected.indices.any { expected[it] != buffer[it] }) return false
    }
}

private suspend fun saveArchive(resolver: ContentResolver, uri: Uri, archive: MobileArchive) {
    currentCoroutineContext().ensureActive()
    checkNotNull(resolver.openOutputStream(uri, "wt")).use { output ->
        while (true) {
            currentCoroutineContext().ensureActive()
            val chunk = archive.readChunk()
            if (chunk.isEmpty()) break
            currentCoroutineContext().ensureActive()
            output.write(chunk)
        }
    }
    currentCoroutineContext().ensureActive()
    archive.rewind()
    checkNotNull(resolver.openInputStream(uri)).use { check(verifyArchiveCopy(it, archive::readChunk)) }
}

private suspend fun loadArchive(resolver: ContentResolver, uri: Uri, archive: MobileArchive) {
    currentCoroutineContext().ensureActive()
    checkNotNull(resolver.openInputStream(uri)).use { input ->
        val buffer = ByteArray(BUFFER_SIZE)
        while (true) {
            currentCoroutineContext().ensureActive()
            val count = input.read(buffer)
            if (count < 0) break
            check(count > 0)
            currentCoroutineContext().ensureActive()
            archive.writeChunk(if (count == buffer.size) buffer else buffer.copyOf(count))
        }
    }
}

// Pick the document from the signed-out screen before asking for any
// secrets. Only the operation kind survives a trip to the system picker.
internal class ArchiveController(
    private val app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val signedOut: () -> Boolean,
    private val restored: (String) -> Unit,
) {
    var view by mutableStateOf<ArchiveForm?>(null)
        private set
    private var picker: ArchiveChoice? = null
    private var document: Uri? = null
    private var generation = 0L
    private var work: Job? = null
    private var handle: MobileArchive? = null
    private val providers = Dispatchers.IO.limitedParallelism(1)

    fun pick(choice: ArchiveChoice, launch: () -> Unit) {
        if (!signedOut() || view != null || picker != null) return
        picker = choice
        try {
            launch()
        } catch (_: RuntimeException) {
            picker = null
            view = ArchiveForm(choice, problem = R.string.archive_file_error, terminal = true)
        }
    }

    fun receive(uri: Uri?, restoring: Boolean) {
        val choice = picker ?: return
        if ((choice == ArchiveChoice.Restore) != restoring) return
        picker = null
        if (!signedOut() || uri == null) return
        if (uri.scheme != ContentResolver.SCHEME_CONTENT) {
            view = ArchiveForm(choice, problem = R.string.archive_file_error, terminal = true)
            return
        }
        document = uri
        val initial = ArchiveForm(choice, busy = !restoring)
        view = initial
        if (restoring) return
        val ticket = ++generation
        work = scope.launch {
            try {
                val key = withContext(io) { newArchiveKey() }
                if (generation == ticket) view = initial.copy(key = key, busy = false)
            } catch (_: LinkageError) {
                if (generation == ticket) view = initial.copy(busy = false, problem = R.string.error_engine, terminal = true)
            }
        }
    }

    fun export(alias: String, password: String, proof: String?, media: Boolean, challenge: String, saved: Boolean) {
        val page = view ?: return
        if (!page.canExport(alias, password, challenge, saved)) return
        perform { archive, uri ->
            val login = alias.trim().takeUnless { page.choice == ArchiveChoice.Legacy }
            val summary = withContext(io) { archive.prepare(login, password, proof, page.key, media) }
            withContext(providers) { saveArchive(app.contentResolver, uri, archive) }
            page.copy(key = "", summary = summary, problem = null)
        }
    }

    fun inspect(key: String) {
        val page = view ?: return
        if (!page.restoring || page.summary != null || key.isBlank()) return
        perform { archive, uri ->
            withContext(providers) { loadArchive(app.contentResolver, uri, archive) }
            val summary = withContext(io) { archive.inspect(key) }
            page.copy(summary = summary, problem = null)
        }
    }

    fun restore(alias: String, password: String) {
        val page = view ?: return
        if (!page.restoring || page.summary == null) return
        perform(alias.trim()) { archive, _ ->
            withContext(io) { archive.restore(alias.trim(), password) }
            null
        }
    }

    private fun perform(login: String? = null, action: suspend (MobileArchive, Uri) -> ArchiveForm?) {
        val page = view ?: return
        val uri = document ?: return
        if (!signedOut() || page.busy || page.terminal || page.finished) return
        val ticket = ++generation
        view = page.copy(busy = true, problem = null)
        work = scope.launch(start = CoroutineStart.UNDISPATCHED) {
            var opened = handle
            var retain = false
            try {
                if (opened == null) withContext(io + NonCancellable) {
                    opened = MobileArchive.begin(app.noBackupFilesDir.absolutePath)
                }
                ensureActive()
                val archive = checkNotNull(opened)
                handle = archive
                val result = action(archive, uri)
                if (generation != ticket || !signedOut()) return@launch
                if (result == null) {
                    document = null
                    view = null
                    restored(checkNotNull(login))
                } else {
                    retain = result.restoring && result.summary != null
                    view = result
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (generation != ticket) return@launch
                val problem = when {
                    error is MobileException.SecondFactor -> R.string.error_factor
                    error is MobileException.AccountExists -> R.string.archive_exists
                    !page.restoring && error is MobileException.Profile -> R.string.error_unlock
                    page.restoring && page.summary == null -> R.string.archive_read_error
                    else -> R.string.archive_file_error
                }
                val terminal = problem == R.string.archive_file_error || problem == R.string.archive_exists
                view = page.copy(key = if (terminal) "" else page.key, problem = problem, terminal = terminal)
            } finally {
                if (!retain) {
                    val archive = opened
                    if (handle === archive) handle = null
                    if (archive != null) withContext(io + NonCancellable) { archive.close() }
                }
            }
        }
    }

    fun close(keepPicker: Boolean = false) {
        ++generation
        if (!keepPicker) picker = null
        // An active operation closes its own handle in finally. An idle
        // preview has transferred ownership to this controller.
        val preview = handle.takeIf { view?.busy == false }
        document = null
        view = null
        handle?.cancel()
        handle = null
        work?.cancel()
        work = null
        if (preview != null) scope.launch(io + NonCancellable) { preview.close() }
    }
}
