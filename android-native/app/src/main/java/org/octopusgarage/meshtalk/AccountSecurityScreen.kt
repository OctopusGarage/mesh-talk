package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch

@Composable
internal fun AccountSecurityScreen(
    page: SecurityView, security: SecurityController, offline: Boolean, disconnect: () -> Unit, pick: () -> Unit,
) {
    // Never save secrets to the activity instance state or a navigation entry.
    var password by remember(page.identity.accountId, page.setup) { mutableStateOf("") }
    var alias by remember(page.identity.accountId) { mutableStateOf("") }
    var proof by remember(page.setup) { mutableStateOf("") }
    var saved by remember(page.setup) { mutableStateOf(false) }
    var confirmDisable by remember { mutableStateOf(false) }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val status = page.status
    val setup = page.setup
    var replacing by remember(page.identity.accountId) { mutableStateOf(false) }
    if (replacing || page.rekeying) {
        AccountRekey(page, security, offline, disconnect) { replacing = false }
        return
    }
    AccountScreen(stringResource(R.string.security_title), security::close) {
        if (page.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        page.notice?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.primary) }
        page.problem?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        if (page.problem == R.string.security_unavailable) {
            OutlinedButton(onClick = security::open) { Text(stringResource(R.string.security_reload)) }
            return@AccountScreen
        }
        if (page.legacy) {
            Text(stringResource(R.string.security_add_login))
            LoginName(alias, !page.busy) { if (it.length <= 128) alias = it }
        } else if (status == null) {
            return@AccountScreen
        } else {
            IdentityText(stringResource(R.string.login_name), page.identity.loginName.orEmpty())
            Text(
                stringResource(if (status.enabled) R.string.security_on else R.string.security_off),
                style = MaterialTheme.typography.titleMedium,
            )
            if (status.enabled) Text(stringResource(R.string.recovery_count, status.recoveryRemaining.toInt()))
            Text(stringResource(R.string.security_sync), style = MaterialTheme.typography.bodySmall)
            if (status.syncPending) {
                Text(stringResource(R.string.security_pending), color = MaterialTheme.colorScheme.error)
            }
        }
        if (setup != null) {
            Text(stringResource(R.string.security_manual))
            Text(setup.manualSeed.chunked(4).joinToString(" "), fontFamily = FontFamily.Monospace)
            Text(stringResource(R.string.recovery_title), style = MaterialTheme.typography.titleMedium)
            Text(stringResource(R.string.recovery_hint), style = MaterialTheme.typography.bodySmall)
            setup.recoveryCodes.forEachIndexed { index, code ->
                Text("${index + 1}. $code", fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodySmall)
            }
            if (page.exported) {
                Text(stringResource(R.string.recovery_exported))
            } else if (page.destinationReady) {
                OutlinedButton(onClick = security::saveRecovery, enabled = !page.busy) {
                    Text(stringResource(R.string.recovery_write))
                }
            }
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .toggleable(saved, enabled = !page.busy, role = Role.Checkbox) { saved = it },
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Checkbox(saved, onCheckedChange = null)
                Text(stringResource(R.string.recovery_confirm), Modifier.padding(start = 12.dp))
            }
            OutlinedTextField(
                proof, { if (it.length <= 6 && it.all { c -> c in '0'..'9' }) proof = it },
                label = { Text(stringResource(R.string.security_code)) },
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !page.busy,
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.NumberPassword),
                visualTransformation = PasswordVisualTransformation(),
            )
            Button(
                onClick = { security.confirm(proof, saved); proof = "" },
                enabled = page.canConfirm(proof, saved), modifier = Modifier.fillMaxWidth(),
            ) { Text(stringResource(R.string.security_enable)) }
            return@AccountScreen
        }
        if (status?.enabled == false && !status.syncPending) {
            Text(stringResource(R.string.security_setup_hint))
            Text(stringResource(R.string.recovery_file_hint), style = MaterialTheme.typography.bodySmall)
            OutlinedButton(
                enabled = !page.busy,
                onClick = {
                    password = ""
                    security.chooseDestination(pick)
                },
            ) {
                Text(stringResource(if (page.destinationReady) R.string.recovery_selected else R.string.recovery_select))
            }
        }
        OutlinedTextField(
            password, { if (it.length <= 1024) password = it },
            label = { Text(stringResource(R.string.password)) }, singleLine = true,
            visualTransformation = PasswordVisualTransformation(),
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
            enabled = !page.busy, modifier = Modifier.fillMaxWidth(),
        )
        val ready = !page.busy && password.isNotBlank()
        when {
            page.legacy -> Button(
                onClick = { security.addLogin(alias, password); password = "" },
                enabled = ready && alias.isNotBlank(), modifier = Modifier.fillMaxWidth(),
            ) { Text(stringResource(R.string.security_name_action)) }
            status?.syncPending == true -> Button(
                onClick = { security.retry(password); password = "" },
                enabled = ready, modifier = Modifier.fillMaxWidth(),
            ) { Text(stringResource(R.string.security_retry)) }
            status?.enabled == true -> {
                OutlinedTextField(
                    proof, { if (it.length <= 128) proof = it },
                    label = { Text(stringResource(R.string.second_factor)) },
                    singleLine = true, enabled = !page.busy, modifier = Modifier.fillMaxWidth(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    visualTransformation = PasswordVisualTransformation(),
                )
                OutlinedButton(
                    onClick = { confirmDisable = true }, enabled = ready && proof.isNotBlank(),
                    modifier = Modifier.fillMaxWidth(),
                ) { Text(stringResource(R.string.security_disable)) }
            }
            else -> Button(
                onClick = { security.begin(password); password = "" },
                enabled = ready, modifier = Modifier.fillMaxWidth(),
            ) { Text(stringResource(R.string.security_begin)) }
        }
        page.biometricEnabled?.let { enabled ->
            HorizontalDivider()
            Text(stringResource(R.string.biometric_detail), style = MaterialTheme.typography.bodySmall)
            OutlinedButton(
                onClick = {
                    val current = if (enabled) "" else password
                    password = ""
                    proof = ""
                    scope.launch { security.changeDeviceUnlock(context, current) }
                },
                enabled = !page.busy && (enabled || ready), modifier = Modifier.fillMaxWidth(),
            ) {
                Text(stringResource(if (enabled) R.string.biometric_forget else R.string.biometric_enable))
            }
        }
        if (status != null) {
            HorizontalDivider()
            TextButton(onClick = {
                password = ""
                proof = ""
                replacing = true
            }, enabled = !page.busy) {
                Text(stringResource(R.string.rekey_title), color = MaterialTheme.colorScheme.error)
            }
        }
    }
    if (confirmDisable && status?.enabled == true && !page.busy) {
        AlertDialog(
            onDismissRequest = { confirmDisable = false },
            title = { Text(stringResource(R.string.security_disable)) },
            text = { Text(stringResource(R.string.security_disable_confirm)) },
            confirmButton = {
                TextButton(onClick = {
                    confirmDisable = false
                    security.disable(password, proof)
                    password = ""
                    proof = ""
                }) { Text(stringResource(R.string.security_disable)) }
            },
            dismissButton = { TextButton(onClick = { confirmDisable = false }) { Text(stringResource(R.string.cancel)) } },
        )
    }
}
