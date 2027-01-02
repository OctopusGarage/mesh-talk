package org.octopusgarage.meshtalk

import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext

@Composable
internal fun Portrait(url: String?, name: String, label: Int = R.string.profile_photo, compact: Boolean = false) {
    val bitmap by produceState<ImageBitmap?>(null, url) {
        value = null
        if (url != null) {
            value = withContext(Dispatchers.Default) { AvatarImage.decode(url)?.asImageBitmap() }
        }
    }
    val current = bitmap
    if (current != null) {
        Image(current, stringResource(label), Modifier.size(if (compact) 38.dp else 88.dp).clip(CircleShape),
            contentScale = ContentScale.Crop)
    } else {
        Avatar(name, nearby = false, self = true, description = stringResource(label))
    }
}

@Composable
internal fun EditProfile(page: ProfileView, editor: ProfileController, pick: () -> Unit) {
    val draft = page.draft
    var discard by remember { mutableStateOf(false) }
    val leave = {
        if (page.dirty && !page.busy) discard = true else editor.close()
    }
    AccountScreen(stringResource(R.string.my_profile), leave) {
        if (page.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        page.problem?.let {
            Text(stringResource(it), color = MaterialTheme.colorScheme.error)
            if (it == R.string.profile_conflict || it == R.string.profile_error) {
                OutlinedButton(onClick = editor::open) { Text(stringResource(R.string.profile_reload)) }
            }
        }
        if (draft != null) {
            Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
                Portrait(draft.avatar, draft.displayName)
                TextButton(onClick = pick, enabled = !page.dirty && !page.busy) {
                    Text(stringResource(R.string.choose_photo))
                }
                if (draft.avatar != null) {
                    TextButton(onClick = { editor.edit(draft.copy(avatar = null)) }, enabled = !page.busy) {
                        Text(stringResource(R.string.remove_photo))
                    }
                }
            }
            Text(stringResource(if (page.dirty) R.string.photo_save_first else R.string.photo_privacy),
                style = MaterialTheme.typography.bodySmall)
            val name = draft.displayName.trim()
            val count = name.codePointCount(0, name.length)
            OutlinedTextField(
                draft.displayName, { if (it.length <= 128) editor.edit(draft.copy(displayName = it)) },
                label = { Text(stringResource(R.string.display_name)) }, modifier = Modifier.fillMaxWidth(),
                singleLine = true, enabled = !page.busy, isError = count !in 1..50,
                supportingText = { Text("$count / 50") },
            )
            val bytes = draft.bio.toByteArray().size
            OutlinedTextField(
                draft.bio, { if (it.length <= 4096) editor.edit(draft.copy(bio = it)) },
                label = { Text(stringResource(R.string.profile_bio)) }, modifier = Modifier.fillMaxWidth(),
                minLines = 3, maxLines = 7, enabled = !page.busy, isError = bytes > 2048,
                supportingText = { Text(stringResource(R.string.profile_bytes, bytes)) },
            )
            Text(stringResource(R.string.profile_public), style = MaterialTheme.typography.bodySmall)
            Button(onClick = editor::save, enabled = page.canSave, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.save))
            }
            IdentityText(stringResource(R.string.account), draft.accountId)
        }
    }
    if (discard) {
        AlertDialog(
            onDismissRequest = { discard = false },
            title = { Text(stringResource(R.string.discard_profile)) },
            confirmButton = { TextButton(onClick = editor::close) { Text(stringResource(R.string.discard)) } },
            dismissButton = { TextButton(onClick = { discard = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
