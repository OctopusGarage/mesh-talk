package org.octopusgarage.meshtalk

import android.content.ContentResolver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Process
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.res.stringResource
import androidx.core.content.IntentCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.OperationState
import uniffi.mesh_talk_mobile.PhoneIdentity

// Never save an incoming payload, URI, caller-provided destination or operation ID.
internal sealed interface ShareInput {
    class Text(val body: String) : ShareInput
    class Document(val sources: List<Uri>, val photo: Boolean) : ShareInput
}

internal fun readShare(intent: Intent): ShareInput? {
    if (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return null
    val multiple = intent.action == Intent.ACTION_SEND_MULTIPLE
    if (!multiple && intent.action != Intent.ACTION_SEND) return null
    return try {
        val clip = intent.clipData
        if (multiple || intent.hasExtra(Intent.EXTRA_STREAM)) {
            if (intent.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION == 0) return null
            val sources = if (multiple) {
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java) ?: return null
            } else {
                listOf(IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java) ?: return null)
            }
            if (!validSelection(sources) { uri ->
                    uri.scheme == ContentResolver.SCHEME_CONTENT && !uri.authority.isNullOrBlank() &&
                        uri.toString().length <= 8192
                }) return null
            if (clip != null && (clip.itemCount != sources.size ||
                    sources.indices.any { clip.getItemAt(it).uri != sources[it] })) return null
            // Keep a batch in file mode. A broad caller MIME type cannot
            // turn every stream into a photo or enable media processing.
            ShareInput.Document(sources.toList(), sources.size == 1 && intent.type?.startsWith("image/") == true)
        } else {
            if (intent.type != "text/plain" || clip != null &&
                (clip.itemCount != 1 || clip.getItemAt(0).uri != null)) return null
            val body = intent.getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString() ?: return null
            if (body.length > Composer.MAX_BYTES || !Composer(body).valid) return null
            ShareInput.Text(body)
        }
    } catch (_: RuntimeException) {
        // Extras from another application can be malformed or of the wrong type.
        null
    }
}

internal fun hasReadGrant(context: Context, uri: Uri): Boolean =
    context.checkUriPermission(uri, Process.myPid(), Process.myUid(), Intent.FLAG_GRANT_READ_URI_PERMISSION) ==
        PackageManager.PERMISSION_GRANTED

internal data class ShareReview(
    val input: ShareInput,
    val target: AttachmentTarget? = null,
    val busy: Boolean = false,
    val result: Int? = null,
) {
    fun choose(me: PhoneIdentity, recipient: ForwardRecipient, label: String) =
        copy(target = AttachmentTarget(me.accountId, me.deviceId, recipient.id, label))

    fun canSend(me: PhoneIdentity) =
        input is ShareInput.Text && target?.matches(me) == true && !busy && result == null
}

internal class ShareController(
    private val scope: CoroutineScope,
    private val access: MessageAccess,
    private val identity: () -> PhoneIdentity?,
    private val files: AttachmentController,
) {
    var review by mutableStateOf<ShareReview?>(null, referentialEqualityPolicy())
        private set
    private var work: Job? = null

    fun offer(input: ShareInput): Boolean {
        if (review != null || !files.availableForShare) return false
        review = ShareReview(input)
        return true
    }

    fun choose(page: ShareReview, person: ForwardRecipient, label: String) {
        val me = identity() ?: return
        if (review !== page || page.target != null) return
        val selected = page.choose(me, person, label)
        review = when (val input = page.input) {
            is ShareInput.Text -> selected
            is ShareInput.Document -> {
                if (files.receiveShare(checkNotNull(selected.target), input)) null
                else selected.copy(result = R.string.share_unavailable)
            }
        }
    }

    fun send(page: ShareReview) {
        val me = identity() ?: return
        if (review !== page || !page.canSend(me)) return
        val body = (page.input as ShareInput.Text).body
        val target = checkNotNull(page.target)
        val waiting = page.copy(busy = true)
        review = waiting
        work = scope.launch {
            val result = access(true) { owner ->
                // Mint a device-bound operation only after explicit confirmation.
                val status = owner.shareText(target.conversation, body, owner.groupOperationId())
                when (status?.state) {
                    null, OperationState.COMMITTED -> R.string.file_queued
                    OperationState.REJECTED, OperationState.CANCELLED -> R.string.share_rejected
                    else -> R.string.file_group_pending
                }
            }
            if (review === waiting) review = page.copy(result = result ?: R.string.share_uncertain)
        }
    }

    fun close() {
        review = null
        work?.cancel()
        work = null
    }
}

@Composable
internal fun ShareScreen(page: ShareReview, me: PhoneIdentity, phone: PhoneModel) {
    val controller = phone.shares
    val self = stringResource(R.string.message_self)
    val target = page.target
    if (target == null) {
        RecipientPicker(phone.forwarding, controller::close, R.string.share_to) {
            controller.choose(page, it, if (it.self) self else it.name)
        }
        return
    }
    AccountScreen(stringResource(R.string.share_to), controller::close) {
        IdentityText(stringResource(R.string.share_from, me.displayName), me.accountId)
        IdentityText(target.label, target.conversation)
        (page.input as? ShareInput.Text)?.let { Text(it.body) }
        when {
            page.busy -> LinearProgressIndicator()
            page.result != null -> {
                Text(stringResource(page.result))
                Button(onClick = controller::close) { Text(stringResource(R.string.close)) }
            }
            else -> {
                Button(onClick = { controller.send(page) }, enabled = page.canSend(me)) {
                    Text(stringResource(R.string.send_message))
                }
                TextButton(onClick = controller::close) { Text(stringResource(R.string.cancel)) }
            }
        }
    }
}
