package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.os.SystemClock
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import uniffi.mesh_talk_mobile.Message
import uniffi.mesh_talk_mobile.Protection

// These two objects are intentionally not data classes. Each reveal has
// unique identity, and its transient content must never enter a state dump.
internal class RevealRequest(val source: String, val id: String, val mode: Protection)

internal class TemporaryContent(val text: String?, val image: Bitmap?, private val expiry: Long?) {
    fun lifetime(now: Long) = expiry?.let { (it - now).coerceIn(0L, 30_000L) } ?: 30_000L
}

internal class ProtectedMessages(
    private val load: suspend (String, String, String?) -> TemporaryContent?,
) {
    private var active = false
    var current by mutableStateOf<RevealRequest?>(null)
        private set

    fun foreground(visible: Boolean) {
        active = visible
        if (!visible) current = null
    }

    fun begin(source: String, id: String, mode: Protection) {
        if (active && current == null) current = RevealRequest(source, id, mode)
    }

    fun close(request: RevealRequest) {
        if (current === request) current = null
    }

    suspend fun read(request: RevealRequest, password: String?): TemporaryContent? {
        if (current !== request || request.mode == Protection.AUTHENTICATE && password.isNullOrEmpty()) return null
        return load(request.source, request.id, password)?.takeIf { current === request }
    }
}

internal fun protectedMessages(access: MessageAccess) = ProtectedMessages { source, id, password ->
    val data = access(false) { it.revealMessage(source, id, password) } ?: return@ProtectedMessages null
    val expiry = data.expiresInMs?.let { SystemClock.elapsedRealtime() + it.toLong() }
    try {
        withContext(Dispatchers.Default) {
            if (data.image) TemporaryContent(null, AvatarImage.protectedPreview(data.body), expiry)
            else TemporaryContent(data.body.decodeToString(throwOnInvalidSequence = true), null, expiry)
        }
    } catch (cancel: CancellationException) {
        throw cancel
    } catch (_: Exception) {
        null
    } finally {
        data.body.fill(0)
    }
}

internal fun Protection.action() = if (this == Protection.CLICK) R.string.reveal_tap else R.string.reveal_verify

@Composable
internal fun ProtectedViewer(reader: ProtectedMessages, source: String, rows: Map<String, Message>) {
    val request = reader.current ?: return
    val row = rows[request.id]
    DisposableEffect(request) { onDispose { reader.close(request) } }
    if (request.source != source || row == null || row.recalled || row.protection != request.mode) {
        LaunchedEffect(request) { reader.close(request) }
        return
    }
    key(request) { RevealDialog(reader, request) }
}

@Composable
private fun RevealDialog(reader: ProtectedMessages, request: RevealRequest) {
    val verify = request.mode == Protection.AUTHENTICATE
    val scope = rememberCoroutineScope()
    var password by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    var content by remember { mutableStateOf<TemporaryContent?>(null) }
    fun close() = reader.close(request)
    suspend fun show() {
        if (busy || content != null) return
        busy = true
        failed = false
        val proof = password.takeIf { verify }
        password = ""
        val result = reader.read(request, proof)
        if (reader.current !== request) return
        busy = false
        if (result == null) failed = true
        else if (result.lifetime(SystemClock.elapsedRealtime()) == 0L) close()
        else content = result
    }
    LaunchedEffect(request) { if (!verify) show() }
    val display = content
    if (display != null) LaunchedEffect(display) {
        delay(display.lifetime(SystemClock.elapsedRealtime()))
        close()
    }
    AlertDialog(
        onDismissRequest = ::close,
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        title = { Text(stringResource(R.string.reveal_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.reveal_limit), style = MaterialTheme.typography.bodySmall)
                when {
                    display != null -> {
                        display.image?.let { image ->
                            Image(image.asImageBitmap(), stringResource(R.string.reveal_title),
                                Modifier.fillMaxWidth().heightIn(max = 400.dp))
                        }
                        display.text?.let { Text(it) }
                    }
                    busy -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    verify -> OutlinedTextField(
                        password, { password = it }, singleLine = true,
                        label = { Text(stringResource(R.string.current_password)) },
                        visualTransformation = PasswordVisualTransformation(),
                    )
                }
                if (failed) Text(stringResource(R.string.reveal_error), color = LocalMeshColors.current.destructive)
            }
        },
        confirmButton = {
            if (display == null && !busy) {
                TextButton(onClick = { scope.launch { show() } }, enabled = !verify || password.isNotEmpty()) {
                    Text(stringResource(if (verify) R.string.reveal_verify else R.string.try_again))
                }
            }
        },
        dismissButton = {
            TextButton(onClick = ::close) {
                Text(stringResource(if (display == null) R.string.close else R.string.reveal_hide))
            }
        },
    )
}
