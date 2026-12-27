package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Date
import uniffi.mesh_talk_mobile.ArchiveSummary

@Composable
internal fun ArchiveScreen(page: ArchiveForm, controller: ArchiveController) {
    BackHandler { controller.close() }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = { controller.close() }) {
                Text(stringResource(if (page.busy) R.string.cancel else R.string.back))
            }
            Text(stringResource(if (page.restoring) R.string.archive_restore else R.string.archive_export),
                style = MaterialTheme.typography.titleMedium)
        }
        if (page.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            Column(Modifier.widthIn(max = 480.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) body@{
                page.problem?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                if (page.terminal) return@body
                if (page.finished) Text(stringResource(R.string.archive_success), style = MaterialTheme.typography.titleLarge)
                page.summary?.let { ArchiveContents(it) }
                when {
                    page.finished -> Button(onClick = { controller.close() }, modifier = Modifier.fillMaxWidth()) {
                        Text(stringResource(R.string.close))
                    }
                    page.restoring && page.summary == null -> InspectArchive(page, controller)
                    else -> ArchiveAccess(page, controller)
                }
            }
        }
    }
}

@Composable
private fun ArchiveContents(summary: ArchiveSummary) {
    val time = DateFormat.getDateTimeInstance(DateFormat.MEDIUM, DateFormat.SHORT).format(Date(summary.createdMs.toLong()))
    OutlinedCard(Modifier.fillMaxWidth()) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(time, style = MaterialTheme.typography.titleMedium)
            Text(summary.accountId.chunked(16).joinToString("\n"), fontFamily = FontFamily.Monospace)
            Text(stringResource(R.string.archive_counts, summary.messages.toLong(), summary.groups.toLong(),
                summary.favorites.toLong()))
            if (summary.missingMedia > 0uL || summary.missingFavorites > 0uL) {
                Text(stringResource(R.string.archive_missing, summary.missingMedia.toLong(),
                    summary.missingFavorites.toLong()), color = MaterialTheme.colorScheme.error)
            }
        }
    }
}

@Composable
private fun InspectArchive(page: ArchiveForm, controller: ArchiveController) {
    var key by remember { mutableStateOf("") }
    Text(stringResource(R.string.archive_key_help))
    ArchiveSecret(R.string.archive_key, key, !page.busy) { if (it.length <= 256) key = it }
    Button(
        onClick = { controller.inspect(key); key = "" },
        enabled = !page.busy && key.isNotBlank(), modifier = Modifier.fillMaxWidth(),
    ) { Text(stringResource(R.string.archive_preview)) }
}

@Composable
private fun ArchiveAccess(page: ArchiveForm, controller: ArchiveController) {
    var saved by remember { mutableStateOf(false) }
    var includeMedia by remember { mutableStateOf(false) }
    var challenge by remember { mutableStateOf("") }
    var alias by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirmation by remember { mutableStateOf("") }
    var proof by remember { mutableStateOf("") }
    val enabled = !page.busy
    if (page.restoring) {
        Text(stringResource(R.string.archive_new_device))
    } else {
        Text(stringResource(R.string.archive_save_key))
        if (page.key.isEmpty()) return
        if (!saved) {
            OutlinedCard(Modifier.fillMaxWidth()) {
                Text(page.key.split('-').chunked(2).joinToString("\n") { it.joinToString("-") },
                    Modifier.padding(16.dp), fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.titleLarge)
            }
        }
        ArchiveCheck(R.string.archive_saved, saved, enabled) { saved = it; challenge = "" }
        if (!saved) return
        ArchiveSecret(R.string.archive_challenge, challenge, enabled) { if (it.length <= 8) challenge = it }
        ArchiveCheck(R.string.archive_media, includeMedia, enabled) { includeMedia = it }
    }
    if (page.choice != ArchiveChoice.Legacy) LoginName(alias, enabled) { alias = it }
    ArchiveSecret(R.string.password, password, enabled) { password = it }
    if (page.restoring) {
        ArchiveSecret(R.string.confirm_password, confirmation, enabled) { confirmation = it }
        Text(stringResource(R.string.password_hint), style = MaterialTheme.typography.bodySmall)
    } else if (page.choice == ArchiveChoice.Export) {
        ArchiveSecret(R.string.archive_factor, proof, enabled) { proof = it }
    }
    val ready = if (page.restoring) {
        enabled && alias.isNotBlank() && password.length >= 8 && password == password.trim() && password == confirmation
    } else page.canExport(alias, password, challenge, saved)
    Button(
        onClick = {
            if (page.restoring) controller.restore(alias, password)
            else controller.export(alias, password, proof.trim().ifBlank { null }, includeMedia, challenge, saved)
            password = ""
            proof = ""
            confirmation = ""
        },
        enabled = ready, modifier = Modifier.fillMaxWidth(),
    ) { Text(stringResource(if (page.restoring) R.string.archive_restore else R.string.archive_export)) }
}

@Composable
private fun ArchiveSecret(label: Int, value: String, enabled: Boolean, change: (String) -> Unit) {
    OutlinedTextField(
        value, change, Modifier.fillMaxWidth(), label = { Text(stringResource(label)) },
        enabled = enabled, singleLine = true, visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
    )
}

@Composable
private fun ArchiveCheck(label: Int, checked: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().toggleable(
        value = checked, enabled = enabled, role = Role.Checkbox, onValueChange = change,
    ).padding(vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Checkbox(checked, null, enabled = enabled)
        Text(stringResource(label), Modifier.padding(start = 10.dp))
    }
}
