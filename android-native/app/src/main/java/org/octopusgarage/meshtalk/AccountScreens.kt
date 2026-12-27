package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.LinkSource
import uniffi.mesh_talk_mobile.SyncProgress

@Composable
internal fun LoginName(alias: String, enabled: Boolean, change: (String) -> Unit) {
    OutlinedTextField(
        alias, change, label = { Text("Login name") }, modifier = Modifier.fillMaxWidth(),
        singleLine = true, enabled = enabled, keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
        supportingText = { Text("Use letters, numbers, underscores or hyphens.") },
    )
}

@Composable
private fun AccountScreen(title: String, back: () -> Unit, body: @Composable ColumnScope.() -> Unit) {
    BackHandler(onBack = back)
    Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "Back") }
        Text(title, style = MaterialTheme.typography.titleLarge)
    }
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp), content = body)
}

@Composable
private fun IdentityText(label: String, id: String) {
    Text(label, style = MaterialTheme.typography.labelLarge, color = LocalMeshColors.current.muted_foreground)
    Text(id, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
}

@Composable
internal fun JoinAccount(view: JoinView, linking: LinkingController, scan: () -> Unit) {
    var selected by remember(view.sources) { mutableStateOf<LinkSource?>(null) }
    var code by remember(selected) { mutableStateOf("") }
    var history by remember(selected) { mutableStateOf(true) }
    val source = selected
    AccountScreen("Link this phone", linking::cancelJoin) {
        Text("On your other device, open Linked devices and create a code. Keep both devices on the same Wi-Fi.")
        if (view.scanning || view.joining) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
            Text(if (view.joining) "Verifying your account and preparing this phone…" else "Looking for devices…")
        }
        view.message?.let { Text(it, color = LocalMeshColors.current.muted_foreground) }
        if (!view.joining && !view.scanning) {
            if (source == null) {
                view.sources.forEach { candidate ->
                    OutlinedCard(Modifier.fillMaxWidth().selectable(false, role = Role.Button,
                        onClick = { selected = candidate })) {
                        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            Text(candidate.displayName, style = MaterialTheme.typography.titleMedium)
                            IdentityText("Account", candidate.accountId)
                            IdentityText("Device", candidate.deviceId)
                        }
                    }
                }
                OutlinedButton(onClick = scan, modifier = Modifier.fillMaxWidth()) { Text("Scan again") }
            } else {
                Text(source.displayName, style = MaterialTheme.typography.titleLarge)
                IdentityText("Compare the account ID on both devices", source.accountId)
                IdentityText("Authorizing device", source.deviceId)
                Text("Link only your own devices. This phone will have full account access, even while the other device is offline.")
                OutlinedTextField(
                    code, { code = it.filterNot { c -> c.isWhitespace() || c == '-' }.take(33) },
                    label = { Text("One-time code") }, supportingText = { Text("32 hexadecimal characters") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    visualTransformation = PasswordVisualTransformation(),
                    singleLine = true, modifier = Modifier.fillMaxWidth(),
                )
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(history, { history = it })
                    Text("Sync message history")
                }
                Button(onClick = {
                    linking.join(source, code, history)
                    code = ""
                }, enabled = code.matches(Regex("[0-9a-fA-F]{32}")), modifier = Modifier.fillMaxWidth()) {
                    Text("Link this phone")
                }
                TextButton(onClick = { selected = null }) { Text("Choose another device") }
            }
        }
        TextButton(onClick = linking::cancelJoin) { Text("Cancel") }
    }
}

private fun SyncProgress.label() = when (this) {
    SyncProgress.WAITING -> "Waiting for device"
    SyncProgress.SYNCING -> "Syncing"
    SyncProgress.CURRENT -> "Up to date"
    SyncProgress.RETRYING -> "Retry scheduled"
    SyncProgress.DISABLED -> "Off"
    SyncProgress.UPDATE_REQUIRED -> "Update required"
    SyncProgress.DENIED -> "Access denied"
    SyncProgress.FAILED -> "Sync failed"
}

@Composable
internal fun LinkedDevices(ui: PhoneState, view: DevicesView, linking: LinkingController, nearby: () -> Unit) {
    val me = ui.me ?: return
    var alias by remember(me.loginName) { mutableStateOf(me.loginName.orEmpty()) }
    var password by remember { mutableStateOf("") }
    AccountScreen("Linked devices", { linking.stopInvite(close = true) }) {
        Text(me.displayName, style = MaterialTheme.typography.titleLarge)
        IdentityText("Account", me.accountId)
        IdentityText("This phone", me.deviceId)
        view.overview?.let { overview ->
            overview.siblings.forEach { device ->
                IdentityText("Linked device", device.deviceId)
                Text("Account access · " + device.access.label(), style = MaterialTheme.typography.bodySmall)
                Text("History · " + device.history.label(), style = MaterialTheme.typography.bodySmall)
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Sync message history", Modifier.weight(1f))
                Switch(checked = overview.historyEnabled, onCheckedChange = linking::setHistorySync,
                    enabled = !view.preparing && view.code == null)
            }
        }
        HorizontalDivider()
        Text("Link another device", style = MaterialTheme.typography.titleMedium)
        Text("Link only devices you own. A linked device gets permanent account access, including your login and two-step verification settings. Locking this phone won’t revoke that access.")
        view.message?.let { Text(it, color = LocalMeshColors.current.muted_foreground) }
        when {
            view.code != null -> {
                Text(view.code.chunked(4).chunked(4).joinToString("\n") { it.joinToString(" ") },
                    fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleLarge)
                Text("Use once within two minutes. Keep this screen open until the new device is linked.")
                OutlinedButton(onClick = { linking.stopInvite() }) { Text("Cancel code") }
            }
            view.preparing -> LinearProgressIndicator(Modifier.fillMaxWidth())
            ui.network != NetworkState.Active -> {
                Text("Nearby makes this device visible on your Wi-Fi network.")
                Button(onClick = nearby, enabled = ui.network != NetworkState.Starting) {
                    Text(if (ui.network == NetworkState.Waiting) "Waiting for Wi-Fi" else "Enable Nearby")
                }
            }
            me.invisible -> Text("Turn off Invisible in Nearby before linking.")
            else -> {
                if (me.loginName == null) {
                    Text("Choose a login name for your existing account. You’ll use it with your current password on all devices.")
                    LoginName(alias, true) { alias = it }
                } else Text("Login name · " + me.loginName)
                OutlinedTextField(password, { password = it }, label = { Text("Current password") },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(), singleLine = true)
                Button(onClick = {
                    linking.invite(alias.trim(), password)
                    password = ""
                }, enabled = alias.isNotBlank() && password.isNotBlank(), modifier = Modifier.fillMaxWidth()) {
                    Text("Create one-time code")
                }
            }
        }
    }
}
