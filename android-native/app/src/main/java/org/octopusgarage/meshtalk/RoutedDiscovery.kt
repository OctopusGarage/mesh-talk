package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.PhoneIdentity

@Composable
internal fun RoutedDiscovery(me: PhoneIdentity, phone: PhoneModel) {
    var opened by remember(me.deviceId) { mutableStateOf(false) }
    TextButton(onClick = { opened = true }) {
        Text(stringResource(if (me.routed) R.string.routed_active else R.string.routed_title))
    }
    if (!opened) return
    // The address lives only in this dialog. Never restore it on another network.
    var address by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var message by remember(me.routed, me.invisible) { mutableStateOf<Int?>(null) }
    val scope = rememberCoroutineScope()
    fun runRequest(request: suspend () -> Boolean, success: Int?) {
        if (busy) return
        busy = true
        message = null
        scope.launch {
            try {
                message = if (request()) success else R.string.routed_error
            } finally {
                busy = false
            }
        }
    }
    AlertDialog(
        onDismissRequest = { if (!busy) opened = false },
        title = { Text(stringResource(R.string.routed_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(stringResource(R.string.routed_detail))
                if (me.routed) {
                    if (me.invisible) {
                        Text(stringResource(R.string.discovery_hidden))
                    } else {
                        OutlinedTextField(
                            value = address,
                            onValueChange = {
                                address = it.takeIf { value -> value.length <= 64 }.orEmpty()
                                message = if (it.length > 64) R.string.routed_error else null
                            },
                            label = { Text(stringResource(R.string.routed_ip)) },
                            placeholder = { Text("192.0.2.1:47474") },
                            singleLine = true, enabled = !busy,
                            keyboardOptions = KeyboardOptions(autoCorrectEnabled = false),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Button(enabled = address.isNotBlank() && !busy, onClick = {
                            runRequest({ phone.findDevice(address) }, R.string.routed_sent)
                        }) { Text(stringResource(R.string.routed_find)) }
                    }
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                message?.let { Text(stringResource(it)) }
            }
        },
        confirmButton = {
            TextButton(enabled = !busy, onClick = {
                runRequest({ phone.setRoutedDiscovery(!me.routed) }, null)
            }) {
                Text(stringResource(if (me.routed) R.string.routed_disable else R.string.routed_enable))
            }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = { opened = false }) { Text(stringResource(R.string.close)) }
        },
    )
}
