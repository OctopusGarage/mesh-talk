package org.octopusgarage.meshtalk

import android.app.Activity
import android.media.projection.MediaProjectionManager
import android.os.Build
import androidx.activity.compose.LocalActivity
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.res.stringResource

@Composable
internal fun CaptureControls(owner: ScreenSharing, camera: Boolean) {
    if (Build.VERSION.SDK_INT < 34) return
    val activity = LocalActivity.current as? MainActivity ?: return
    val manager = remember(activity) { activity.getSystemService(MediaProjectionManager::class.java) } ?: return
    val transition = LocalPermissionTransition.current
    var confirm by remember { mutableStateOf(false) }
    val key = owner.key
    if (owner.failed) Text(stringResource(R.string.share_failed), color = MaterialTheme.colorScheme.error)
    when (owner.phase) {
        CapturePhase.Off -> OutlinedButton(onClick = { confirm = true }) {
            Text(stringResource(R.string.share_screen))
        }
        CapturePhase.Asking -> if (key != null && !owner.waitingForWindow) {
            // Register for just this attempt, including after rotation.
            DisposableEffect(activity, key) {
                val picker = activity.activityResultRegistry.register(
                    "call-capture-$key", ActivityResultContracts.StartActivityForResult(),
                ) { result ->
                    transition.end()
                    owner.result(key, result.data.takeIf { result.resultCode == Activity.RESULT_OK })
                }
                if (owner.launchOnce(key)) {
                    try {
                        transition.launch { picker.launch(manager.createScreenCaptureIntent()) }
                    } catch (_: RuntimeException) {
                        owner.stop(key, failed = true)
                    }
                }
                onDispose { picker.unregister() }
            }
        }
        CapturePhase.Granted, CapturePhase.Starting, CapturePhase.Live -> {
            if (owner.phase == CapturePhase.Live) Text(stringResource(R.string.share_running))
            else LinearProgressIndicator()
            if (key != null) Button(onClick = { owner.stop(key) }) { Text(stringResource(R.string.share_stop)) }
        }
        CapturePhase.Stopping -> LinearProgressIndicator()
    }
    if (confirm) AlertDialog(
        onDismissRequest = { confirm = false },
        title = { Text(stringResource(R.string.share_screen)) },
        text = { Text(stringResource(R.string.share_explain)) },
        confirmButton = {
            Button(onClick = {
                confirm = false
                owner.request(camera)?.let { ticket ->
                    if (!CaptureIndicator.open(activity, ticket)) owner.allowPicker(ticket)
                }
            }) {
                Text(stringResource(R.string.share_choose))
            }
        },
        dismissButton = { TextButton(onClick = { confirm = false }) { Text(stringResource(R.string.cancel)) } },
    )
}
