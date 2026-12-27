package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.ContactVerification

@Composable
internal fun VerifyContact(account: String, phone: PhoneModel, close: () -> Unit) {
    var current by remember(account) { mutableStateOf<ContactVerification?>(null) }
    var comparing by remember(account) { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(account) {
        current = phone.verification(account)
        busy = false
    }
    val verified = current?.verified
    val selected = comparing
    val removing = selected != null && selected == verified
    AlertDialog(
        onDismissRequest = { if (!busy) close() },
        title = { Text(stringResource(R.string.verify_contact)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                IdentityText(stringResource(R.string.account), account)
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                else if (failed || current == null) {
                    Text(stringResource(R.string.verify_unavailable), color = MaterialTheme.colorScheme.error)
                } else if (selected != null) {
                    if (verified != null && !removing) IdentityText(stringResource(R.string.verified_device), verified)
                    IdentityText(stringResource(R.string.device), selected)
                    Text(stringResource(if (removing) R.string.verify_remove_detail else R.string.verify_compare))
                } else {
                    verified?.let { pin ->
                        IdentityText(stringResource(R.string.verified_device), pin)
                        OutlinedButton(onClick = { comparing = pin }) { Text(stringResource(R.string.verify_remove)) }
                    }
                    val devices = checkNotNull(current).devices
                    if (devices.isEmpty()) Text(stringResource(R.string.verify_offline))
                    devices.filterNot { it == verified }.forEach { candidate ->
                        IdentityText(stringResource(R.string.device), candidate)
                        Button(onClick = { comparing = candidate }) {
                            Text(stringResource(R.string.verify_check))
                        }
                    }
                }
            }
        },
        confirmButton = {
            if (selected != null && !failed) {
                TextButton(enabled = !busy, onClick = {
                    busy = true
                    scope.launch {
                        try {
                            if (phone.verifyDevice(account, verified, selected.takeUnless { removing })) {
                                current = phone.verification(account)
                                comparing = null
                            } else failed = true
                        } finally {
                            busy = false
                        }
                    }
                }) {
                    Text(stringResource(if (removing) R.string.verify_remove else R.string.verify_matched))
                }
            }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = {
                if (selected != null && !failed) comparing = null else close()
            }) { Text(stringResource(if (selected != null && !failed) R.string.cancel else R.string.close)) }
        },
    )
}
