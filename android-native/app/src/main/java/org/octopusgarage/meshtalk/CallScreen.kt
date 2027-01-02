package org.octopusgarage.meshtalk

import android.Manifest
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import org.webrtc.EglBase
import org.webrtc.RendererCommon
import org.webrtc.SurfaceViewRenderer

@Composable
internal fun CallScreen(call: CallView, calls: DirectCalls, files: AttachmentController) {
    val sharing = calls.media?.sharing
    var expanded by remember(call.lifetime) { mutableStateOf(false) }
    val engine = calls.media
    val graphics = engine?.context
    if (expanded && call.phase == CallPhase.Live && call.video && engine != null && graphics != null) {
        Presentation(call, engine, graphics) { expanded = false }
        return
    }
    BackHandler(onBack = calls::hangUp)
    if (call.phase == CallPhase.Permission) {
        MediaPermission(call, call.video, { calls.cameraUnavailable(call) }) { calls.permission(call, it) }
    }
    val status = when (call.phase) {
        CallPhase.Incoming -> R.string.call_incoming
        CallPhase.Calling -> R.string.call_calling
        CallPhase.Ringing -> R.string.call_ringing
        CallPhase.Live -> R.string.call_live
        CallPhase.Ended -> call.outcome ?: R.string.call_ended
        else -> R.string.call_connecting
    }
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp, vertical = 24.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically),
    ) {
        Text(stringResource(if (call.video) R.string.call_video else R.string.call_audio),
            style = MaterialTheme.typography.labelLarge, color = MaterialTheme.colorScheme.primary)
        Text(call.name, style = MaterialTheme.typography.headlineSmall, maxLines = 2, overflow = TextOverflow.Ellipsis)
        Text(call.account, style = MaterialTheme.typography.bodySmall)
        Text(stringResource(status), style = MaterialTheme.typography.titleMedium)
        if (engine != null && graphics != null && call.video && call.phase == CallPhase.Live) {
            Box(Modifier.fillMaxWidth().aspectRatio(4f / 3f)) {
                VideoTile(graphics, engine.incoming, false, Modifier.fillMaxSize())
                if (call.camera && sharing?.presenting != true) VideoTile(graphics, engine.outgoing, true,
                    Modifier.align(Alignment.BottomEnd).fillMaxWidth(0.30f).aspectRatio(3f / 4f))
            }
            if (sharing != null) CaptureControls(sharing, call.camera)
            OutlinedButton(enabled = sharing?.busy != true, onClick = { expanded = true }) { Text(stringResource(R.string.call_expand)) }
        }
        if (call.phase == CallPhase.Incoming) {
            Button(onClick = calls::accept, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.call_accept))
            }
        }
        if (call.phase == CallPhase.Live) {
            BoardControls(call, calls, files)
            OutlinedButton(onClick = calls::toggleMute) {
                Text(stringResource(if (call.muted) R.string.call_unmute else R.string.call_mute))
            }
            if (call.routes != null) AudioOutputPicker(call.routes) { calls.chooseOutput(call, it) }
            else OutlinedButton(onClick = calls::toggleSpeaker) {
                Text(stringResource(if (call.speaker) R.string.call_auto_audio else R.string.call_speaker))
            }
            if (call.video) OutlinedButton(enabled = sharing?.busy != true, onClick = calls::toggleCamera) {
                Text(stringResource(if (call.camera) R.string.call_stop_video else R.string.call_start_video))
            }
        }
        if (call.phase == CallPhase.Ended) {
            Button(onClick = calls::hangUp) { Text(stringResource(R.string.close)) }
        } else {
            Button(onClick = calls::hangUp, modifier = Modifier.fillMaxWidth(),
                colors = ButtonDefaults.buttonColors(containerColor = MaterialTheme.colorScheme.error)) {
                Text(stringResource(if (call.phase == CallPhase.Incoming) R.string.call_decline else R.string.call_end))
            }
        }
    }
}

@Composable
internal fun MediaPermission(
    call: Any, video: Boolean, cameraUnavailable: () -> Unit = {}, granted: (Boolean) -> Unit,
) {
    val context = LocalContext.current
    val transition = LocalPermissionTransition.current
    val required = remember(video) {
        if (video) listOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.CAMERA)
        else listOf(Manifest.permission.RECORD_AUDIO)
    }
    fun missing() = required.filter { context.checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        transition.end()
        granted(missing().isEmpty())
    }
    LaunchedEffect(call) {
        if (video && !context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            cameraUnavailable()
            return@LaunchedEffect
        }
        val need = missing()
        if (need.isEmpty()) granted(true)
        else try {
            transition.launch { permission.launch(need.toTypedArray()) }
        } catch (_: RuntimeException) {
            granted(false)
        }
    }
}

@Composable
internal fun VideoTile(
    graphics: EglBase.Context, video: CallVideo, local: Boolean, modifier: Modifier,
    events: RendererCommon.RendererEvents? = null,
) {
    AndroidView(
        modifier = modifier,
        factory = { context ->
            SurfaceViewRenderer(context).apply {
                init(graphics, events)
                if (events != null) setEnableHardwareScaler(true)
                setZOrderMediaOverlay(local)
                setMirror(local)
                setScalingType(RendererCommon.ScalingType.SCALE_ASPECT_FIT)
                video.attach(this)
            }
        },
        onRelease = { renderer ->
            video.detach(renderer)
            renderer.release()
        },
    )
}
