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
import uniffi.mesh_talk_mobile.LinkSource
import uniffi.mesh_talk_mobile.PhoneIdentity

@Composable
internal fun SwitchDevice(me: PhoneIdentity, view: SwitchView, switching: AccountSwitchController) {
    var selection by remember(view.sources) { mutableStateOf<LinkSource?>(null) }
    val source = selection
    AccountScreen(stringResource(R.string.switch_device), switching::back) {
        view.message?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
        when {
            view.submitting || view.scanning -> {
                LinearProgressIndicator(Modifier.fillMaxWidth())
                Text(stringResource(if (view.submitting) R.string.join_pending else R.string.looking_for_devices))
            }
            source == null -> {
                Text(stringResource(R.string.join_instructions))
                IdentityText(stringResource(R.string.switch_current), me.accountId)
                view.sources.forEach { peer ->
                    LinkSourceCard(peer) { selection = peer }
                }
                OutlinedButton(onClick = { switching.scan(rescan = true) }, modifier = Modifier.fillMaxWidth()) {
                    Text(stringResource(R.string.scan_again))
                }
            }
            else -> key(source.accountId, source.deviceId) {
                var password by remember { mutableStateOf("") }
                var code by remember { mutableStateOf("") }
                var confirmed by remember { mutableStateOf(false) }
                Text(stringResource(R.string.switch_consequences))
                OutlinedCard(Modifier.fillMaxWidth()) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(me.displayName, style = MaterialTheme.typography.titleMedium)
                        IdentityText(stringResource(R.string.switch_current), me.accountId)
                        HorizontalDivider()
                        Text(source.displayName, style = MaterialTheme.typography.titleMedium)
                        IdentityText(stringResource(R.string.switch_target), source.accountId)
                        IdentityText(stringResource(R.string.source_device), source.deviceId)
                    }
                }
                Text(stringResource(R.string.join_warning), style = MaterialTheme.typography.bodySmall)
                DeviceLossHelp()
                OutlinedTextField(
                    password, { password = it }, label = { Text(stringResource(R.string.current_password)) },
                    singleLine = true, modifier = Modifier.fillMaxWidth(),
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                )
                PairingCodeField(code) { code = it }
                Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .toggleable(confirmed, role = Role.Checkbox, onValueChange = { confirmed = it }),
                    horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = confirmed, onCheckedChange = null)
                    Text(stringResource(R.string.switch_confirm), Modifier.weight(1f))
                }
                Button(
                    enabled = view.canSubmit(me.accountId, source, confirmed, password, code),
                    modifier = Modifier.fillMaxWidth(),
                    onClick = {
                        switching.submit(source, confirmed, password, code)
                        password = ""
                        code = ""
                        confirmed = false
                    },
                ) { Text(stringResource(R.string.switch_submit)) }
                TextButton(onClick = { selection = null }) { Text(stringResource(R.string.choose_another_device)) }
            }
        }
        TextButton(onClick = switching::back) { Text(stringResource(R.string.cancel)) }
    }
}
