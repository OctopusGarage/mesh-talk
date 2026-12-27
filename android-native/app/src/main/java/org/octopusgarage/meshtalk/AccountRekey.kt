package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp

internal fun rekeyReady(
    current: String, next: String, repeated: String, proof: String, factor: Boolean, confirmed: Boolean,
): Boolean = confirmed && current.isNotBlank() && (!factor || proof.isNotBlank()) &&
    next.isNotBlank() && next == repeated && current.trim() != next.trim() &&
    next.length >= 8 && next.encodeToByteArray().size <= 1024

@Composable
internal fun AccountRekey(
    page: SecurityView, security: SecurityController, offline: Boolean,
    disconnect: () -> Unit, back: () -> Unit,
) {
    var current by remember { mutableStateOf("") }
    var next by remember { mutableStateOf("") }
    var repeated by remember { mutableStateOf("") }
    var proof by remember { mutableStateOf("") }
    var confirmed by remember { mutableStateOf(false) }
    AccountScreen(stringResource(R.string.rekey_title), {
        if (page.rekeying) security.cancelRekey() else back()
    }) {
        Text(stringResource(R.string.lost_device_authority))
        Text(stringResource(R.string.rekey_detail))
        IdentityText(stringResource(R.string.switch_current), page.identity.accountId)
        if (page.busy) {
            LinearProgressIndicator(Modifier.fillMaxWidth())
            return@AccountScreen
        }
        page.problem?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        if (!offline || page.identity.connected) {
            Text(stringResource(R.string.rekey_offline))
            OutlinedButton(onClick = disconnect) { Text(stringResource(R.string.disconnect)) }
            return@AccountScreen
        }
        val status = page.status ?: return@AccountScreen
        SecretField(R.string.password, current) { current = it }
        if (status.enabled) SecretField(R.string.second_factor, proof) { proof = it }
        SecretField(R.string.rekey_password, next) { next = it }
        SecretField(R.string.confirm_password, repeated) { repeated = it }
        Text(stringResource(R.string.password_hint), style = MaterialTheme.typography.bodySmall)
        Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .toggleable(confirmed, role = Role.Checkbox) { confirmed = it },
            verticalAlignment = Alignment.CenterVertically) {
            Checkbox(confirmed, onCheckedChange = null)
            Text(stringResource(R.string.rekey_confirm), Modifier.padding(start = 12.dp))
        }
        Button(
            onClick = {
                security.rekey(current, next, proof.trim().takeIf { status.enabled })
                current = ""
                next = ""
                repeated = ""
                proof = ""
                confirmed = false
            },
            enabled = rekeyReady(current, next, repeated, proof, status.enabled, confirmed),
            modifier = Modifier.fillMaxWidth(),
            colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error,
                contentColor = MaterialTheme.colorScheme.onError),
        ) { Text(stringResource(R.string.rekey_submit)) }
    }
}

@Composable
private fun SecretField(label: Int, value: String, change: (String) -> Unit) {
    OutlinedTextField(
        value, { if (it.length <= 1024) change(it) },
        label = { Text(stringResource(label)) }, modifier = Modifier.fillMaxWidth(), singleLine = true,
        visualTransformation = PasswordVisualTransformation(),
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
    )
}
