package org.octopusgarage.meshtalk

import android.media.AudioDeviceInfo
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.res.stringResource

@Composable
private fun CallOutput.description(): String {
    val label = when (type) {
        AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> R.string.call_earpiece
        AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER_SAFE -> R.string.call_loudspeaker
        AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES -> R.string.call_wired
        AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_USB_DEVICE, AudioDeviceInfo.TYPE_USB_ACCESSORY -> R.string.call_usb
        AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET,
        AudioDeviceInfo.TYPE_BLE_SPEAKER, AudioDeviceInfo.TYPE_BLUETOOTH_A2DP -> R.string.call_bluetooth
        AudioDeviceInfo.TYPE_HEARING_AID -> R.string.call_hearing_aid
        else -> R.string.call_output
    }
    val title = stringResource(label)
    return when {
        label == R.string.call_earpiece || label == R.string.call_loudspeaker || name.isBlank() -> title
        else -> "$title · $name"
    }
}

@Composable
internal fun AudioOutputPicker(routes: CallRoutes, choose: (CallOutput?) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val title = stringResource(R.string.call_output)
    val current = routes.active?.description() ?: stringResource(R.string.call_automatic)
    OutlinedButton(onClick = { open = true }) { Text("$title · $current", maxLines = 2) }
    routes.pending?.let { Text(stringResource(R.string.call_switching, it.description())) }
    if (routes.unavailable) Text(stringResource(R.string.call_route_failed), color = MaterialTheme.colorScheme.error)
    if (open) SingleChoiceDialog(
        title = title, detail = current, enabled = true,
        options = listOf(null) + routes.outputs, current = routes.preferred,
        label = { it?.description() ?: stringResource(R.string.call_automatic) },
        dismiss = { open = false }, select = choose,
    )
}
