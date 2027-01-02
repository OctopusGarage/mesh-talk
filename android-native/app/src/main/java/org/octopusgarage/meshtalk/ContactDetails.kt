package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.ContactProfile
import uniffi.mesh_talk_mobile.Person

internal fun validAlias(value: String) =
    value.length <= 512 && value.codePointCount(0, value.length) <= 256 &&
        value.toByteArray().size <= 1024 && value.none { it.isISOControl() }

@Composable
internal fun ContactDetails(
    peer: Person,
    phone: PhoneModel,
    self: Boolean,
    connected: Boolean,
    selection: ClearRequest?,
    close: () -> Unit,
) {
    // Keep the version that opened the sheet even if a sibling changes
    // the displayed name. Reopening explicitly adopts the current version.
    val original = remember(peer.accountId) { peer.label }
    val profile by produceState<ContactProfile?>(null, peer.accountId) {
        value = phone.contactProfile(peer.accountId)
    }
    val actions = rememberCoroutineScope()
    var pinned by remember(peer.accountId) { mutableStateOf(original?.pinned == true) }
    var input by remember(peer.accountId) { mutableStateOf(original?.alias.orEmpty()) }
    var saving by remember { mutableStateOf(false) }
    var failed by remember { mutableStateOf(false) }
    val stale = !self && (original == null || original != peer.label)
    var verifying by remember(peer.accountId) { mutableStateOf(false) }
    var clearing by remember(peer.accountId) { mutableStateOf<ClearRequest?>(null) }
    clearing?.let { request ->
        val label = if (self) stringResource(R.string.message_self) else peer.name
        ClearHistoryDialog(phone.localHistory, request, selection, label, close)
        return
    }
    val contact = if (self) null else phone.contactDirectory.review(peer.accountId)
    var change by remember(peer.accountId) { mutableStateOf<ContactDecision?>(null) }
    change?.let { decision ->
        ChangeContactDialog(phone.contactDirectory, peer.name, decision, contact) { change = null }
        return
    }
    var permissions by remember(peer.accountId) { mutableStateOf(false) }
    if (!self && permissions) {
        PermissionDialog(phone.personalPermissions, connected, peer) { permissions = false }
        return
    }
    if (verifying) {
        VerifyContact(peer.accountId, phone) { verifying = false }
        return
    }
    AlertDialog(
        onDismissRequest = { if (!saving) close() },
        title = { Text(stringResource(R.string.view_account)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                val card = profile?.takeIf { it.accountId == peer.accountId }
                val name = card?.displayName?.takeIf { it.isNotBlank() } ?: peer.originalName
                card?.avatar?.let { url -> key(url) { Portrait(url, name) } }
                Text(name, style = MaterialTheme.typography.titleMedium)
                card?.bio?.takeIf { it.isNotBlank() }?.let { Text(it) }
                SelectionContainer { Text(peer.accountId, fontFamily = FontFamily.Monospace) }
                if (self) OutlinedButton(onClick = {
                    close()
                    phone.linking.showDevices()
                }) {
                    Text(stringResource(R.string.linked_devices))
                }
                if (!self) OutlinedButton(enabled = !saving, onClick = { permissions = true }) {
                    Text(stringResource(R.string.privacy_title))
                }
                if (!self) OutlinedButton(enabled = !saving, onClick = { verifying = true }) {
                    Text(stringResource(R.string.verify_contact))
                }
                if (selection != null) TextButton(enabled = !saving, onClick = { clearing = selection }) {
                    Text(stringResource(R.string.history_action), color = LocalMeshColors.current.destructive)
                }
                if (!self && original != null) {
                    OutlinedTextField(
                        value = input,
                        onValueChange = { if (validAlias(it)) { input = it; failed = false } },
                        label = { Text(stringResource(R.string.contact_alias)) },
                        modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !saving && !stale,
                    )
                    ChoiceRow(stringResource(R.string.contact_pin), pinned, !saving && !stale) {
                        pinned = it
                        failed = false
                    }
                    Text(stringResource(R.string.contact_privacy), style = MaterialTheme.typography.bodySmall)
                }
                if (!self) {
                    OutlinedButton(enabled = !saving && contact != null, onClick = {
                        contact?.let { change = ContactDecision(it, delete = false) }
                    }) { Text(stringResource(R.string.contact_hide)) }
                    TextButton(enabled = !saving && contact != null, onClick = {
                        contact?.let { change = ContactDecision(it, delete = true) }
                    }) { Text(stringResource(R.string.contact_delete), color = LocalMeshColors.current.destructive) }
                }
                if (failed || stale) Text(
                    stringResource(R.string.contact_unavailable), color = MaterialTheme.colorScheme.error,
                )
                if (saving) LinearProgressIndicator(Modifier.fillMaxWidth())
            }
        },
        confirmButton = {
            if (!self && original != null && !stale) {
                val changed = pinned != original.pinned || input.trim() != original.alias.orEmpty()
                TextButton(enabled = changed && !saving, onClick = {
                    saving = true
                    actions.launch {
                        try {
                            if (phone.editContact(peer.accountId, original, pinned, input)) close() else failed = true
                        } finally { saving = false }
                    }
                }) { Text(stringResource(R.string.save)) }
            }
        },
        dismissButton = {
            TextButton(enabled = !saving, onClick = close) { Text(stringResource(R.string.close)) }
        },
    )
}
