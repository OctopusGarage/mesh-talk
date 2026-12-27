package org.octopusgarage.meshtalk

import android.app.Application
import android.net.Uri
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.MyProfile
import uniffi.mesh_talk_mobile.PhoneIdentity

internal data class ProfileView(
    val original: MyProfile? = null,
    val draft: MyProfile? = null,
    val busy: Boolean = false,
    val problem: Int? = null,
) {
    val dirty get() = draft != original
    val canSave get() = !busy && dirty && draft?.let {
        val name = it.displayName.trim()
        name.isNotEmpty() && name.codePointCount(0, name.length) <= 50 &&
            name.none { char -> char.isISOControl() } && it.bio.toByteArray().size <= 2048
    } == true
}

// No persisted URI grants or saved form state. An external picker can lock the
// app. Accept its result only for the same user, device and signed revision.
private data class PhotoRequest(
    val account: String, val device: String, val version: String?,
    val uri: Uri? = null,
)

internal class ProfileController(
    private val app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val identity: () -> PhoneIdentity?,
    private val refresh: (MobileSession) -> Unit,
) {
    var view by mutableStateOf<ProfileView?>(null, referentialEqualityPolicy())
        private set
    private var reading: Job? = null
    private var pending: PhotoRequest? = null

    fun open() = load(null)

    private fun load(request: PhotoRequest?) {
        val owner = session() ?: return
        val page = ProfileView(busy = true)
        reading?.cancel()
        view = page
        reading = scope.launch {
            try {
                val original = withContext(io) { owner.myProfile() }
                if (session() !== owner || view !== page) return@launch
                var next = ProfileView(original, original)
                if (request != null) {
                    next = if (original.version != request.version || original.accountId != request.account) {
                        next.copy(problem = R.string.profile_conflict)
                    } else {
                        try {
                            val image = withContext(Dispatchers.IO) {
                                AvatarImage.read(app.contentResolver, checkNotNull(request.uri))
                            }
                            next.copy(draft = original.copy(avatar = image))
                        } catch (error: Exception) {
                            if (error is CancellationException) throw error
                            next.copy(problem = R.string.photo_error)
                        }
                    }
                }
                if (session() === owner && view === page) view = next
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() === owner && view === page) view = ProfileView(problem = R.string.profile_error)
            }
        }
    }

    fun edit(next: MyProfile) {
        val page = view ?: return
        val original = page.original ?: return
        if (page.busy || original.accountId != next.accountId || next.version != original.version) return
        view = page.copy(draft = next, problem = null)
    }

    fun pick(launch: () -> Unit) {
        val page = view ?: return
        val me = identity() ?: return
        val saved = page.original ?: return
        if (pending != null || page.busy || page.dirty || me.accountId != saved.accountId) return
        pending = PhotoRequest(me.accountId, me.deviceId, saved.version)
        try {
            launch()
        } catch (_: RuntimeException) {
            pending = null
            view = page.copy(problem = R.string.photo_error)
        }
    }

    fun receive(uri: Uri?) {
        val request = pending ?: return
        pending = if (uri == null) null else request.copy(uri = uri)
        resumePicker()
    }

    fun resumePicker() {
        val request = pending ?: return
        val me = identity() ?: return
        if (request.uri == null) return
        pending = null
        if (me.deviceId == request.device && me.accountId == request.account) load(request)
    }

    fun save() {
        val owner = session() ?: return
        val page = view?.takeIf { it.canSave } ?: return
        val draft = page.draft ?: return
        val busy = page.copy(busy = true, problem = null)
        view = busy
        scope.launch {
            try {
                withContext(io) { owner.saveMyProfile(draft) }
                if (session() === owner && view === busy) {
                    view = null
                    refresh(owner)
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() === owner && view === busy) {
                    view = page.copy(problem = when (error) {
                        is MobileException.Conflict -> R.string.profile_conflict
                        is MobileException.InvalidInput -> R.string.profile_invalid
                        else -> R.string.profile_error
                    })
                    refresh(owner)
                }
            }
        }
    }

    fun close() {
        reading?.cancel()
        reading = null
        view = null
    }

    fun clear() {
        pending = null
        close()
    }
}
