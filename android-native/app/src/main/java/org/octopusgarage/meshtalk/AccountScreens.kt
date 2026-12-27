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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.LinkSource

@Composable
internal fun LoginName(alias: String, enabled: Boolean, change: (String) -> Unit) {
    OutlinedTextField(
        alias, change, label = { Text(stringResource(R.string.login_name)) }, modifier = Modifier.fillMaxWidth(),
        singleLine = true, enabled = enabled, keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
        supportingText = { Text(stringResource(R.string.login_name_hint)) },
    )
}

@Composable
internal fun AccountScreen(title: String, back: () -> Unit, body: @Composable ColumnScope.() -> Unit) {
    BackHandler(onBack = back)
    Row(Modifier.fillMaxWidth().padding(8.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back)) }
        Text(title, style = MaterialTheme.typography.titleLarge)
    }
    Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(20.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp), content = body)
}

@Composable
internal fun IdentityText(label: String, id: String) {
    Text(label, style = MaterialTheme.typography.labelLarge, color = LocalMeshColors.current.muted_foreground)
    Text(id, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
}

@Composable
internal fun JoinAccount(view: JoinView, linking: LinkingController, scan: () -> Unit) {
    var selected by remember(view.sources) { mutableStateOf<LinkSource?>(null) }
    var code by remember(selected) { mutableStateOf("") }
    var history by remember(selected) { mutableStateOf(true) }
    val source = selected
    AccountScreen(stringResource(R.string.link_phone), linking::cancelJoin) {
        Text(stringResource(R.string.join_instructions))
        if (view.scanning || view.joining) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
            Text(if (view.joining) stringResource(R.string.join_pending) else stringResource(R.string.looking_for_devices))
        }
        view.message?.let { Text(stringResource(it), color = LocalMeshColors.current.muted_foreground) }
        if (!view.joining && !view.scanning) {
            if (source == null) {
                view.sources.forEach { candidate ->
                    LinkSourceCard(candidate) { selected = candidate }
                }
                OutlinedButton(onClick = scan, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.scan_again)) }
            } else {
                Text(source.displayName, style = MaterialTheme.typography.titleLarge)
                IdentityText(stringResource(R.string.compare_account_id), source.accountId)
                IdentityText(stringResource(R.string.source_device), source.deviceId)
                Text(stringResource(R.string.join_warning))
                DeviceLossHelp()
                PairingCodeField(code) { code = it }
                ChoiceRow(stringResource(R.string.sync_history), history, true) { history = it }
                Button(onClick = {
                    linking.join(source, code, history)
                    code = ""
                }, enabled = validPairingCode(code), modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.link_phone))
                }
                TextButton(onClick = { selected = null }) { Text(stringResource(R.string.choose_another_device)) }
            }
        }
        TextButton(onClick = linking::cancelJoin) { Text(stringResource(R.string.cancel)) }
    }
}

@Composable
internal fun DeviceLossHelp() {
    var open by remember { mutableStateOf(false) }
    TextButton(onClick = { open = true }) { Text(stringResource(R.string.lost_device_title)) }
    if (open) AlertDialog(
        onDismissRequest = { open = false },
        title = { Text(stringResource(R.string.lost_device_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.lost_device_authority))
                Text(stringResource(R.string.lost_device_steps))
                Text(stringResource(R.string.rekey_location, stringResource(R.string.security_title),
                    stringResource(R.string.rekey_title)))
            }
        },
        confirmButton = { TextButton(onClick = { open = false }) { Text(stringResource(R.string.close)) } },
    )
}

@Composable
internal fun LinkedDevices(ui: PhoneState, view: DevicesView, linking: LinkingController,
    switching: AccountSwitchController, nearby: () -> Unit,
) {
    val me = ui.me ?: return
    val loginName = me.loginName
    var alias by remember(loginName) { mutableStateOf(loginName.orEmpty()) }
    var password by remember { mutableStateOf("") }
    val overview = view.overview
    val allEnabled = overview != null && overview.historyEnabled && overview.attachmentsEnabled &&
        overview.profileEnabled && overview.appearanceEnabled && overview.contactsEnabled
    var syncAll by remember(overview?.historyEnabled, overview?.attachmentsEnabled, overview?.profileEnabled,
        overview?.appearanceEnabled, overview?.contactsEnabled) { mutableStateOf(false) }
    AccountScreen(stringResource(R.string.linked_devices), { linking.stopInvite(close = true) }) {
        Text(me.displayName, style = MaterialTheme.typography.titleLarge)
        IdentityText(stringResource(R.string.account), me.accountId)
        IdentityText(stringResource(R.string.this_phone), me.deviceId)
        if (overview != null) {
            DeviceSettings(view, overview, linking)
        } else if (view.message == null) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
        }
        HorizontalDivider()
        Text(stringResource(R.string.link_another_device), style = MaterialTheme.typography.titleMedium)
        Text(stringResource(R.string.link_warning))
        DeviceLossHelp()
        view.message?.let { Text(stringResource(it), color = LocalMeshColors.current.muted_foreground) }
        when {
            view.code != null -> {
                Text(view.code.chunked(4).chunked(4).joinToString("\n") { it.joinToString(" ") },
                    fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.titleLarge)
                Text(stringResource(R.string.link_deadline))
                OutlinedButton(onClick = { linking.stopInvite() }) { Text(stringResource(R.string.cancel_code)) }
            }
            view.preparing -> LinearProgressIndicator(Modifier.fillMaxWidth())
            ui.network != NetworkState.Active -> {
                Text(stringResource(R.string.visibility_notice))
                Button(onClick = nearby, enabled = ui.network != NetworkState.Starting) {
                    Text(if (ui.network == NetworkState.Waiting) stringResource(R.string.waiting_wifi) else stringResource(R.string.enable_nearby))
                }
            }
            me.invisible -> Text(stringResource(R.string.link_visible_only))
            else -> {
                if (loginName == null) {
                    Text(stringResource(R.string.choose_existing_name))
                    LoginName(alias, true) { alias = it }
                } else Text(stringResource(R.string.login_summary, loginName))
                if (allEnabled) {
                    Text(stringResource(R.string.sync_all_on))
                } else {
                    ChoiceRow(stringResource(R.string.sync_all_link), syncAll, view.editable) { syncAll = it }
                }
                if (syncAll || allEnabled) {
                    Text(stringResource(R.string.sync_all_hint), style = MaterialTheme.typography.bodySmall)
                }
                OutlinedTextField(password, { password = it }, label = { Text(stringResource(R.string.current_password)) },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(), singleLine = true)
                Button(onClick = {
                    linking.invite(alias.trim(), password, syncAll)
                    password = ""
                }, enabled = view.editable && alias.isNotBlank() && password.isNotBlank(), modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.generate_code))
                }
            }
        }
        HorizontalDivider()
        Text(stringResource(R.string.switch_explanation), style = MaterialTheme.typography.bodySmall)
        OutlinedButton(modifier = Modifier.fillMaxWidth(), onClick = { switching.scan() },
            enabled = view.editable && ui.network == NetworkState.Active && !me.invisible) {
            Text(stringResource(R.string.switch_device))
        }
    }
}

@Composable
internal fun LinkSourceCard(candidate: LinkSource, choose: () -> Unit) {
    OutlinedCard(Modifier.fillMaxWidth().selectable(false, role = Role.Button,
        onClick = choose)) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(candidate.displayName, style = MaterialTheme.typography.titleMedium)
            IdentityText(stringResource(R.string.account), candidate.accountId)
            IdentityText(stringResource(R.string.device), candidate.deviceId)
        }
    }
}

@Composable
internal fun PairingCodeField(code: String, change: (String) -> Unit) {
    OutlinedTextField(
        code, { change(it.filterNot { c -> c.isWhitespace() || c == '-' }.take(33)) },
        label = { Text(stringResource(R.string.one_time_code)) }, supportingText = { Text(stringResource(R.string.code_hint)) },
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
        visualTransformation = PasswordVisualTransformation(),
        singleLine = true, modifier = Modifier.fillMaxWidth(),
    )
}
