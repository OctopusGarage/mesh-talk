package org.octopusgarage.meshtalk

import android.app.Application
import android.content.ContentResolver
import android.net.Uri
import androidx.compose.runtime.*
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.*

internal data class SecurityView(
    val identity: PhoneIdentity,
    val status: SecurityStatus? = null,
    val setup: AuthenticatorSetup? = null,
    val busy: Boolean = false,
    val destinationReady: Boolean = false,
    val exported: Boolean = false,
    val notice: Int? = null,
    val problem: Int? = null,
) {
    val legacy get() = identity.loginName == null
    fun canConfirm(proof: String, saved: Boolean) =
        !busy && setup != null && saved && proof.length == 6 && proof.all { it in '0'..'9' }
}

// Select the destination before setup. The system picker may lock the app.
// No seed, password or recovery code has to survive leaving the foreground.
private data class RecoveryDestination(val account: String, val device: String, val uri: Uri? = null)

internal class SecurityController(
    private val app: Application,
    private val scope: CoroutineScope,
    private val io: CoroutineDispatcher,
    private val session: () -> MobileSession?,
    private val identity: () -> PhoneIdentity?,
    private val refresh: (MobileSession) -> Unit,
) {
    var view by mutableStateOf<SecurityView?>(null, referentialEqualityPolicy())
        private set
    private var editor: MobileSecurity? = null
    private var expiration: Job? = null
    private var writing: Job? = null
    private var pending: RecoveryDestination? = null
    private var destination: Uri? = null

    fun open() = load(null)

    private fun load(uri: Uri?, notice: Int? = null, problem: Int? = null) {
        val owner = session() ?: return
        val me = identity() ?: return
        close()
        destination = uri
        val page = SecurityView(me, busy = true, destinationReady = uri != null)
        view = page
        scope.launch {
            var opened: MobileSecurity? = null
            try {
                val (current, status) = withContext(io + NonCancellable) {
                    opened = owner.securityEditor(me.accountId)
                    val user = owner.identity()
                    user to if (user.loginName == null) null else owner.securityStatus()
                }
                if (session() !== owner || view !== page) return@launch
                editor = opened
                opened = null
                view = page.copy(identity = current, status = status, busy = false, notice = notice, problem = problem)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() === owner && view === page) {
                    view = page.copy(busy = false, problem = R.string.security_unavailable)
                }
            } finally {
                opened?.let { withContext(io + NonCancellable) { it.cancel(); it.close() } }
            }
        }
    }

    fun watchedEditor() = editor?.takeIf { view?.busy == false }

    fun invalidate(previous: MobileSecurity) {
        if (editor === previous && view?.busy == false) load(null, problem = R.string.security_changed)
    }

    fun chooseDestination(launch: () -> Unit) {
        val page = view ?: return
        if (page.busy || page.setup != null || pending != null || page.status?.enabled != false) return
        pending = RecoveryDestination(page.identity.accountId, page.identity.deviceId)
        try {
            launch()
        } catch (_: RuntimeException) {
            pending = null
            view = page.copy(problem = R.string.recovery_failed)
        }
    }

    fun receive(uri: Uri?) {
        val request = pending ?: return
        pending = if (uri?.scheme != ContentResolver.SCHEME_CONTENT) null else request.copy(uri = uri)
        resumeDestination()
    }

    fun resumeDestination() {
        val request = pending ?: return
        val who = identity() ?: return
        if (request.uri == null) return
        pending = null
        if (who.accountId == request.account && who.deviceId == request.device) load(request.uri)
    }

    fun saveRecovery() {
        val page = view?.takeIf { !it.busy && !it.exported } ?: return
        val codes = page.setup?.recoveryCodes ?: return
        val target = destination ?: return
        val waiting = page.copy(busy = true, problem = null)
        view = waiting
        writing = scope.launch {
            try {
                withContext(Dispatchers.IO) {
                    ensureActive()
                    checkNotNull(app.contentResolver.openOutputStream(target, "wt")).use { stream ->
                        ensureActive()
                        stream.write(codes.joinToString("\n", postfix = "\n").toByteArray())
                    }
                }
                if (view === waiting) {
                    destination = null
                    view = page.copy(exported = true, problem = null)
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (view === waiting) view = page.copy(problem = R.string.recovery_failed)
            }
        }
    }

    fun addLogin(alias: String, password: String) = change { owner, flow ->
        owner.addLogin(flow, alias.trim(), password)
        null
    }

    fun begin(password: String) = change { owner, flow -> owner.beginAuthenticator(flow, password) }

    fun confirm(proof: String, saved: Boolean) {
        if (view?.canConfirm(proof, saved) != true) return
        change { owner, flow ->
            owner.confirmAuthenticator(flow, proof)
            null
        }
    }

    fun disable(password: String, proof: String) = change { owner, flow ->
        owner.disableAuthenticator(flow, password, proof)
        null
    }

    fun retry(password: String) = change { owner, flow ->
        owner.retrySecuritySync(flow, password)
        null
    }

    private fun change(action: (MobileSession, MobileSecurity) -> AuthenticatorSetup?) {
        val page = view?.takeIf { !it.busy } ?: return
        val owner = session() ?: return
        val flow = editor ?: return
        val waiting = page.copy(busy = true, notice = null, problem = null)
        view = waiting
        scope.launch {
            try {
                val setup = withContext(io) { action(owner, flow) }
                if (session() !== owner || view !== waiting) return@launch
                if (setup == null) {
                    refresh(owner)
                    load(null, notice = R.string.security_saved)
                } else {
                    view = waiting.copy(setup = setup, busy = false)
                    expiration = scope.launch {
                        delay(600_000)
                        if (view?.setup === setup) load(null, problem = R.string.security_changed)
                    }
                }
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() !== owner || view !== waiting) return@launch
                val reason = when (error) {
                    is MobileException.SecondFactor -> R.string.error_factor
                    is MobileException.Conflict -> R.string.security_changed
                    is MobileException.AccountExists -> R.string.error_existing
                    is MobileException.InvalidInput -> R.string.error_create
                    else -> R.string.security_error
                }
                if (page.setup != null && error is MobileException.SecondFactor) {
                    view = page.copy(problem = reason)
                } else {
                    load(if (page.setup == null) destination else null, problem = reason)
                }
            }
        }
    }

    fun close() {
        view = null
        destination = null
        expiration?.cancel()
        expiration = null
        writing?.cancel()
        writing = null
        val active = editor
        editor = null
        active?.let {
            it.cancel()
            scope.launch(io + NonCancellable) { it.close() }
        }
    }

    fun clear() {
        pending = null
        close()
    }
}
