package org.octopusgarage.meshtalk

import android.app.Application
import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.os.Build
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
    val biometricEnabled: Boolean? = null,
    val rekeying: Boolean = false,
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
    private val signOutAfterRekey: (Int?) -> Unit,
    private val refresh: (MobileSession) -> Unit,
) {
    var view by mutableStateOf<SecurityView?>(null, referentialEqualityPolicy())
        private set
    private var editor: MobileSecurity? = null
    private var expiration: Job? = null
    private var writing: Job? = null
    private var deviceChange: Job? = null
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
                val (current, status, biometric) = withContext(io + NonCancellable) {
                    opened = owner.securityEditor(me.accountId)
                    val user = owner.identity()
                    Triple(user, user.loginName?.let { owner.securityStatus() }, deviceOption(user.loginName))
                }
                if (session() !== owner || view !== page) return@launch
                editor = opened
                opened = null
                view = page.copy(identity = current, status = status, biometricEnabled = biometric,
                    busy = false, notice = notice, problem = problem)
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

    fun cancelRekey() {
        if (view?.rekeying == true) signOutAfterRekey(R.string.rekey_recovery)
    }

    fun rekey(password: String, next: String, proof: String?) {
        val page = view?.takeIf { !it.busy && !it.identity.connected && it.setup == null } ?: return
        val alias = page.identity.loginName ?: return
        val status = page.status ?: return
        if (status.enabled && proof.isNullOrBlank()) return
        val owner = session() ?: return
        val flow = editor ?: return
        val waiting = page.copy(busy = true, rekeying = true, notice = null, problem = null)
        view = waiting
        scope.launch(NonCancellable) {
            try {
                withContext(io) {
                    owner.rekeyAccount(flow, page.identity.accountId, password, next, proof)
                    // The binding already rejects the previous slot even if the
                    // device key is unavailable while Android removes it.
                    if (Build.VERSION.SDK_INT >= 30 && page.biometricEnabled == true) {
                        try { DeviceUnlock.forget(app, alias) } catch (_: Exception) { }
                    }
                }
                if (session() === owner && view === waiting) signOutAfterRekey(null)
            } catch (error: Exception) {
                if (error is CancellationException) throw error
                if (session() !== owner || view !== waiting) return@launch
                when (error) {
                    is MobileException.SecondFactor -> view = page.copy(problem = R.string.error_factor)
                    is MobileException.InvalidInput -> view = page.copy(problem = R.string.rekey_password)
                    else -> signOutAfterRekey(R.string.rekey_recovery)
                }
            }
        }
    }

    private fun deviceOption(alias: String?): Boolean? {
        if (alias == null || Build.VERSION.SDK_INT < 30) return null
        return try {
            if (DeviceCredential.file(app.noBackupFilesDir, DeviceCredential.slot(alias)).exists()) true
            else false.takeIf { DeviceUnlock.available(app) }
        } catch (_: Exception) {
            null // Unavailable biometrics must not disable account security.
        }
    }

    // Called from the foreground composition. Rotation, lock and closing this
    // editor all cancel a live prompt. Never hold the session lane while waiting.
    suspend fun changeDeviceUnlock(context: Context, password: String) {
        if (Build.VERSION.SDK_INT < 30) return
        val page = view?.takeIf { !it.busy && it.setup == null && it.status != null } ?: return
        val remove = page.biometricEnabled ?: return
        val alias = page.identity.loginName ?: return
        val owner = session() ?: return
        val flow = editor ?: return
        val waiting = page.copy(busy = true, notice = null, problem = null)
        val job = currentCoroutineContext().job
        deviceChange = job
        view = waiting
        try {
            val changed = if (remove) {
                withContext(io) {
                    ensureActive()
                    DeviceUnlock.forget(app, alias)
                }
                true
            } else {
                val binding = withContext(io) { owner.verifyDeviceUnlock(flow, password) }
                if (session() !== owner || view !== waiting) return
                DeviceUnlock.enable(context, alias, binding, password, io) {
                    owner.securityStatus()
                    if (flow.isClosed()) throw IllegalStateException()
                }
            }
            if (session() === owner && view === waiting) {
                view = if (!changed) page else page.copy(biometricEnabled = !remove,
                    notice = R.string.security_saved, problem = null)
            }
        } catch (error: Exception) {
            if (error is CancellationException) throw error
            if (session() === owner && view === waiting) {
                val message = when (error) {
                    is MobileException.Conflict -> R.string.security_changed
                    is MobileException -> R.string.security_error
                    else -> R.string.biometric_change_failed
                }
                deviceChange = null
                load(destination, problem = message)
            }
        } finally {
            if (deviceChange === job) deviceChange = null
            if (view === waiting && session() === owner) load(destination)
        }
    }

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
        deviceChange?.cancel()
        deviceChange = null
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
