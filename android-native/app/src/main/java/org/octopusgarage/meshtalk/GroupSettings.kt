package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import kotlinx.coroutines.*
import uniffi.mesh_talk_mobile.GroupField
import uniffi.mesh_talk_mobile.GroupMetadata
import uniffi.mesh_talk_mobile.GroupMetadataValue
import uniffi.mesh_talk_mobile.GroupUpdate

@Composable
internal fun GroupSettingsDialog(
    groups: GroupController,
    name: String,
    info: GroupMetadata?,
    photo: GroupPhotoRequest?,
    choosePhoto: () -> Unit,
    close: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val resolver = LocalContext.current.contentResolver
    var busy by remember { mutableStateOf(photo != null) }
    var editing by remember { mutableStateOf<GroupUpdate?>(null) }
    var preview by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<Int?>(null) }
    val draft = editing
    val stale = draft != null && !busy && !draft.current(info)
    val back = {
        if (!busy) {
            when {
                error != null || stale || draft == null || photo != null -> close()
                preview && draft.content != null -> preview = false
                else -> { editing = null; preview = false }
            }
        }
    }

    LaunchedEffect(photo) {
        if (photo == null) return@LaunchedEffect
        try {
            if (!photo.review.current(info)) {
                error = R.string.group_content_changed
                return@LaunchedEffect
            }
            val content = withContext(Dispatchers.IO) {
                AvatarImage.read(resolver, checkNotNull(photo.uri), maxUrl = 32 * 1024)
            }
            editing = photo.review.copy(content = content)
            preview = true
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            error = R.string.photo_error
        } finally { busy = false }
    }

    AlertDialog(
        onDismissRequest = back,
        title = { Text(stringResource(when {
            draft == null -> R.string.group_information
            draft.field == GroupField.COVER -> R.string.group_photo
            else -> R.string.group_announcement
        })) },
        text = {
            key(draft?.field, preview) {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(name, style = MaterialTheme.typography.titleMedium)
                    when {
                        busy -> LinearProgressIndicator(Modifier.fillMaxWidth())
                        error != null || stale -> Text(
                            stringResource(error ?: R.string.group_content_changed), color = LocalMeshColors.current.destructive,
                        )
                        draft != null -> {
                            val content = draft.content
                            when {
                                content == null -> Text(stringResource(R.string.group_content_remove))
                                draft.field == GroupField.COVER -> Portrait(content, name, R.string.group_photo)
                                preview -> Text(content)
                                else -> OutlinedTextField(
                                    value = content, onValueChange = {
                                        if (it.length <= 4096) editing = draft.copy(content = it)
                                    },
                                    modifier = Modifier.fillMaxWidth(), minLines = 3, maxLines = 9,
                                    label = { Text(stringResource(R.string.group_announcement)) },
                                    supportingText = { Text(stringResource(R.string.group_content_bytes, content.toByteArray().size)) },
                                    isError = content.isNotEmpty() && !validAnnouncement(content),
                                )
                            }
                            Text(stringResource(R.string.group_content_scope), style = MaterialTheme.typography.bodySmall)
                        }
                        info == null || info.queryPending -> PendingGroupInformation(groups)
                        else -> GroupInformation(info, name, groups, pick = {
                            if (!groups.photos.choose(info, choosePhoto)) error = R.string.photo_error
                        }, change = {
                            editing = it
                            preview = it.content == null
                        })
                    }
                }
            }
        },
        confirmButton = {
            if (draft != null && !stale && error == null) {
                val removing = draft.content == null
                val valid = removing || draft.field == GroupField.COVER ||
                    (validAnnouncement(draft.content.orEmpty()) && draft.content != info?.announcement?.content)
                TextButton(enabled = !busy && valid, onClick = {
                    if (!preview) preview = true
                    else if (!busy) {
                        busy = true
                        scope.launch {
                            if (groups.publish(draft)) close()
                            else { busy = false; error = R.string.group_content_changed }
                        }
                    }
                }) {
                    if (removing) Text(stringResource(if (draft.field == GroupField.COVER)
                        R.string.remove_photo else R.string.group_announcement_remove), color = LocalMeshColors.current.destructive)
                    else Text(stringResource(if (preview) R.string.group_publish else R.string.group_preview))
                }
            }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = back) {
                Text(stringResource(when {
                    draft == null || stale || error != null -> R.string.close
                    preview && draft.content != null && photo == null -> R.string.back
                    else -> R.string.cancel
                }))
            }
        },
    )
}

@Composable
private fun PendingGroupInformation(groups: GroupController) {
    Text(stringResource(R.string.group_content_pending))
    TextButton(onClick = groups::retry) { Text(stringResource(R.string.try_again)) }
}

@Composable
private fun GroupInformation(
    info: GroupMetadata,
    name: String,
    groups: GroupController,
    pick: () -> Unit,
    change: (GroupUpdate) -> Unit,
) {
    Text(stringResource(R.string.group_photo), style = MaterialTheme.typography.titleSmall)
    if (info.coverPending) PendingGroupInformation(groups)
    else {
        val url = info.cover?.content
        Portrait(url, name, R.string.group_photo)
        if (info.canEdit) {
            OutlinedButton(onClick = pick) { Text(stringResource(R.string.choose_photo)) }
            if (url != null) TextButton(onClick = { change(info.review(GroupField.COVER, null)) }) {
                Text(stringResource(R.string.remove_photo), color = LocalMeshColors.current.destructive)
            }
        }
    }
    HorizontalDivider()
    Text(stringResource(R.string.group_announcement), style = MaterialTheme.typography.titleSmall)
    if (info.announcementPending) PendingGroupInformation(groups)
    else {
        val latest = info.announcement
        if (latest == null) Text(stringResource(R.string.group_announcement_none))
        else Publication(latest)
        if (info.canEdit) {
            OutlinedButton(onClick = { change(info.review(GroupField.ANNOUNCEMENT, latest?.content.orEmpty())) }) {
                Text(stringResource(R.string.group_announcement_edit))
            }
            if (latest?.content != null) TextButton(onClick = { change(info.review(GroupField.ANNOUNCEMENT, null)) }) {
                Text(stringResource(R.string.group_announcement_remove), color = LocalMeshColors.current.destructive)
            }
        }
        val previous = info.announcementHistory.filter { it.revision != latest?.revision }.asReversed()
        if (previous.isNotEmpty()) {
            var index by remember(previous) { mutableIntStateOf(0) }
            HorizontalDivider()
            Text(stringResource(R.string.group_previous), style = MaterialTheme.typography.titleSmall)
            PageButtons(index > 0, index < previous.lastIndex, { index-- }, { index++ })
            val entry = previous[index]
            if (entry.removed) Text(stringResource(R.string.group_announcement_removed))
            PublishedAt(entry.authoredAt)
        }
    }
}

@Composable
private fun Publication(value: GroupMetadataValue) {
    Text(value.content ?: stringResource(R.string.group_announcement_removed))
    PublishedAt(value.authoredAt)
}

@Composable
private fun PublishedAt(time: ULong) {
    val date = remember(time) {
        DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(time.toLong()))
    }
    Text(date, style = MaterialTheme.typography.bodySmall)
}
