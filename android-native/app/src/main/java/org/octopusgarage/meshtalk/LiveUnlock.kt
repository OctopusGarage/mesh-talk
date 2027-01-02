package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp

@Composable
internal fun LiveUnlock(phone: PhoneModel) {
    val live = phone.live
    var password by remember { mutableStateOf("") }
    var proof by remember { mutableStateOf("") }
    val busy = live.phase == LivePhase.Verifying
    val options = KeyboardOptions(keyboardType = KeyboardType.Password)
    Column(
        Modifier.safeDrawingPadding().imePadding().verticalScroll(rememberScrollState()).padding(24.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(stringResource(R.string.app_name), style = MaterialTheme.typography.headlineSmall)
        if (phone.calls.view?.phase == CallPhase.Incoming) Text(stringResource(R.string.call_incoming))
        Text(stringResource(R.string.unlock_detail))
        OutlinedTextField(password, { password = it }, enabled = !busy, singleLine = true,
            modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.password)) },
            keyboardOptions = options, visualTransformation = PasswordVisualTransformation())
        OutlinedTextField(proof, { proof = it }, enabled = !busy, singleLine = true,
            modifier = Modifier.fillMaxWidth(), label = { Text(stringResource(R.string.archive_factor)) },
            keyboardOptions = options, visualTransformation = PasswordVisualTransformation())
        if (live.failed) Text(stringResource(R.string.error_unlock), color = MaterialTheme.colorScheme.error)
        Button(
            enabled = !busy && password.isNotEmpty(), modifier = Modifier.fillMaxWidth(),
            onClick = {
                phone.verifyReturn(password, proof.trim().ifEmpty { null })
                password = ""
                proof = ""
            },
        ) { Text(stringResource(R.string.unlock)) }
        TextButton(onClick = phone::lock) { Text(stringResource(R.string.live_stop_lock)) }
    }
}
