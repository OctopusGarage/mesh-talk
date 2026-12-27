package org.octopusgarage.meshtalk

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.FileConsent

@Composable
internal fun AttachmentScreen(
    page: AttachmentView,
    files: AttachmentController,
    forwarding: ForwardController,
    choose: (Boolean) -> Unit,
    save: (String) -> Unit,
) {
    AccountScreen(stringResource(R.string.file_attach), files::close) {
        IdentityText(page.target.label, page.target.conversation)
        page.name?.let { Text(it, style = MaterialTheme.typography.titleMedium) }
        page.bytes?.takeIf { it >= 0 }?.let { Text(stringResource(R.string.file_bytes, it)) }
        if (page.target.card?.encrypted == false) {
            Text(stringResource(R.string.file_plain), color = MaterialTheme.colorScheme.error)
        }
        page.error?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        when {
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
                if (page.oversized || page.bytes == 0L) {
                    Text(stringResource(R.string.file_limit), color = MaterialTheme.colorScheme.error)
                }
                if (page.selected) {
                    if (page.media) Text(stringResource(R.string.file_metadata))
                    Button(onClick = files::confirm, enabled = page.canConfirm) {
                        Text(stringResource(if (page.receiving) R.string.save else R.string.send_message))
                    }
                } else if (page.receiving) {
                    ReceiveFile(page, files, forwarding, save)
                } else {
                    Text(stringResource(R.string.file_limit))
                    Text(stringResource(R.string.file_picker))
                    Button(onClick = { files.pick(false) { choose(false) } }) {
                        Text(stringResource(R.string.file_choose))
                    }
                    OutlinedButton(onClick = { files.pick(true) { choose(true) } }) {
                        Text(stringResource(R.string.file_photo))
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
                if (page.target.card?.media == true && (page.bytes ?: Long.MAX_VALUE) <= 8 * 1024 * 1024) {
                    if (page.preview == null) {
                        OutlinedButton(onClick = files::preview) { Text(stringResource(R.string.file_preview)) }
                    } else {
                        Image(page.preview.asImageBitmap(), page.name, Modifier.fillMaxWidth().heightIn(max = 400.dp))
                    }
                }
                Text(stringResource(R.string.file_picker))
                Button(onClick = { files.pick(false) { save(page.name) } }) {
                    Text(stringResource(R.string.file_save_as))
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
        else -> {
            if (status.consent == FileConsent.DECLINED) {
                Text(stringResource(R.string.file_declined))
            } else {
                Text(stringResource(R.string.file_progress, status.done.toLong(), status.total.toLong()))
            }
            if (status.consent == FileConsent.ASK || status.consent == FileConsent.DECLINED) {
                Button(onClick = { files.decide(true) }, enabled = !page.oversized) {
                    Text(stringResource(R.string.file_accept))
                }
            }
            if (status.consent == FileConsent.ASK || status.consent == FileConsent.ACCEPTED) {
                OutlinedButton(onClick = { files.decide(false) }) { Text(stringResource(R.string.file_decline)) }
            }
        }
    }
    if (status?.ready != true) {
        TextButton(onClick = files::refresh) { Text(stringResource(R.string.try_again)) }
    }
}
