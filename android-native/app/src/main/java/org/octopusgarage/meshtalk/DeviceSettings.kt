package org.octopusgarage.meshtalk

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import uniffi.mesh_talk_mobile.AccessProblem
import uniffi.mesh_talk_mobile.DeviceOverview
import uniffi.mesh_talk_mobile.DeviceProgress
import uniffi.mesh_talk_mobile.SyncOption
import uniffi.mesh_talk_mobile.SyncProgress

@Composable
internal fun ChoiceRow(label: String, checked: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = change),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, Modifier.weight(1f))
        Switch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}

@Composable
internal fun DeviceSettings(view: DevicesView, device: DeviceOverview, linking: LinkingController) {
    var editing by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Text(stringResource(R.string.device_name), style = MaterialTheme.typography.labelLarge)
            Text(device.deviceLabel.ifBlank { "Android" }, style = MaterialTheme.typography.titleMedium)
        }
        TextButton(enabled = view.editable, onClick = { editing = true }) { Text(stringResource(R.string.edit)) }
    }
    if (editing && view.editable) {
        EditDeviceName(device, dismiss = { editing = false }) { label, share ->
            editing = false
            linking.renameDevice(label, share)
        }
    }
    if (device.siblings.isEmpty() && !device.hiddenDevices) {
        Text(stringResource(R.string.device_no_siblings), color = LocalMeshColors.current.muted_foreground)
    }
    device.siblings.forEach { sibling -> key(sibling.deviceId) { LinkedDevice(sibling) } }
    if (device.hiddenDevices) {
        Text(stringResource(R.string.device_hidden), style = MaterialTheme.typography.bodySmall)
    }
    HorizontalDivider()
    Text(stringResource(R.string.sync_settings), style = MaterialTheme.typography.titleMedium)
    Text(stringResource(R.string.sync_detail), style = MaterialTheme.typography.bodySmall)
    Column {
        ChoiceRow(stringResource(R.string.sync_history), device.historyEnabled, view.editable) {
            linking.setSync(SyncOption.HISTORY, it)
        }
        ChoiceRow(stringResource(R.string.sync_attachments), device.attachmentsEnabled, view.editable) {
            linking.setSync(SyncOption.ATTACHMENTS, it)
        }
        ChoiceRow(stringResource(R.string.sync_profile), device.profileEnabled, view.editable) {
            linking.setSync(SyncOption.PROFILE, it)
        }
        ChoiceRow(stringResource(R.string.sync_appearance), device.appearanceEnabled, view.editable) {
            linking.setSync(SyncOption.APPEARANCE, it)
        }
        ChoiceRow(stringResource(R.string.sync_contacts), device.contactsEnabled, view.editable) {
            linking.setSync(SyncOption.CONTACTS, it)
        }
    }
}

@Composable
private fun EditDeviceName(device: DeviceOverview, dismiss: () -> Unit, save: (String, Boolean) -> Unit) {
    var label by remember { mutableStateOf(device.deviceLabel) }
    var share by remember { mutableStateOf(device.shareLabel) }
    val valid = label.toByteArray().size <= 128 && label.none { it.isISOControl() }
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(stringResource(R.string.device_name)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(
                    label, { label = it.take(129) }, modifier = Modifier.fillMaxWidth(), singleLine = true,
                    label = { Text(stringResource(R.string.device_name)) }, isError = !valid,
                    supportingText = { Text(stringResource(if (valid) R.string.device_default else R.string.device_length)) },
                )
                ChoiceRow(stringResource(R.string.device_share), share, true) { share = it }
                Text(stringResource(R.string.device_private), style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = {
            TextButton(enabled = valid, onClick = { save(label, share) }) { Text(stringResource(R.string.save)) }
        },
        dismissButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.cancel)) } },
    )
}

@Composable
private fun LinkedDevice(device: DeviceProgress) {
    var expanded by remember { mutableStateOf(false) }
    val details = stringResource(R.string.device_actions)
    OutlinedCard(Modifier.fillMaxWidth().clickable(role = Role.Button, onClickLabel = details) { expanded = !expanded }) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(device.label ?: stringResource(R.string.device_unknown), Modifier.weight(1f),
                    style = MaterialTheme.typography.titleMedium)
                Text(stringResource(if (device.online) R.string.device_online else R.string.device_offline),
                    style = MaterialTheme.typography.labelLarge)
            }
            if (!device.online) device.lastSeenSeconds?.let {
                val time = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT)
                    .format(Date(it.toLong() * 1000))
                Text(stringResource(R.string.device_last_seen, time), style = MaterialTheme.typography.bodySmall)
            }
            Text(stringResource(R.string.device_access, stringResource(device.access.label())))
            Text(stringResource(R.string.device_content, stringResource(device.content.label())))
            device.problem?.let { Text(stringResource(it.label()), color = MaterialTheme.colorScheme.error) }
            if (expanded) {
                IdentityText(stringResource(R.string.device), device.deviceId)
                Text(stringResource(R.string.device_documents, stringResource(device.documents.label())))
                if (device.pendingFiles > 0uL) Text(stringResource(R.string.device_files, device.pendingFiles.toLong()))
                if (device.legacyFiles) Text(stringResource(R.string.device_legacy_files))
                if (device.attempts > 0u) Text(stringResource(R.string.device_attempts, device.attempts.toLong()))
                if (device.retrySeconds > 0uL) Text(stringResource(R.string.device_retry, device.retrySeconds.toLong()))
            } else {
                Text(details, style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
            }
        }
    }
}

private fun SyncProgress.label() = when (this) {
    SyncProgress.WAITING -> R.string.sync_waiting
    SyncProgress.SYNCING -> R.string.sync_active
    SyncProgress.WAITING_FOR_FILES -> R.string.sync_files
    SyncProgress.CURRENT -> R.string.sync_current
    SyncProgress.RETRYING -> R.string.sync_retry
    SyncProgress.DISABLED -> R.string.sync_disabled
    SyncProgress.UPDATE_REQUIRED -> R.string.sync_upgrade
    SyncProgress.DENIED -> R.string.sync_denied
    SyncProgress.FAILED -> R.string.sync_failed
}

private fun AccessProblem.label() = when (this) {
    AccessProblem.NETWORK -> R.string.device_network_issue
    AccessProblem.PROTOCOL -> R.string.device_protocol_issue
    AccessProblem.INVALID_RECORD -> R.string.device_invalid_record
    AccessProblem.DENIED -> R.string.sync_denied
    AccessProblem.STORAGE -> R.string.device_storage_issue
    AccessProblem.TIMEOUT -> R.string.device_timeout
}
