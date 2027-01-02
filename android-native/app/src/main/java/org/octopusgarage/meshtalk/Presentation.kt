package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.MutableStateFlow
import org.webrtc.EglBase
import org.webrtc.RendererCommon

// This replaces the embedded renderer. It does not add another decoder,
// take snapshots or change what either endpoint sends.
@Composable
internal fun Presentation(
    call: CallView, engine: CallMedia, graphics: EglBase.Context, restore: () -> Unit,
) {
    BackHandler(onBack = restore)
    var preview by remember { mutableStateOf(false) }
    var controls by remember { mutableStateOf(true) }
    var bounds by remember { mutableStateOf(IntSize.Zero) }
    val sizes = remember(engine) { MutableStateFlow<VideoPixels?>(null) }
    val observer = remember(sizes) {
        object : RendererCommon.RendererEvents {
            override fun onFirstFrameRendered() {}
            override fun onFrameResolutionChanged(width: Int, height: Int, rotation: Int) {
                sizes.value = VideoPixels.oriented(width, height, rotation)
            }
        }
    }
    val pixels by sizes.collectAsState()
    val area = remember(bounds, pixels) {
        pixels?.takeIf { bounds.width > 0 && bounds.height > 0 }?.let {
            PresentationArea(bounds.width, bounds.height, it)
        }
    }
    var view by remember(area) { mutableStateOf(area?.fit()) }
    val label = stringResource(R.string.call_shared_content)
    fun toggleSize() {
        if (area != null && area.supportsActual) view = if (view == area.actual()) area.fit() else area.actual()
    }

    Box(Modifier.fillMaxSize().background(Color.Black).clipToBounds().onSizeChanged { bounds = it }) {
        VideoTile(graphics, engine.incoming, false, Modifier.fillMaxSize()
            .semantics { contentDescription = label }
            .pointerInput(area) {
                detectTapGestures(onTap = { controls = !controls }, onDoubleTap = { toggleSize() })
            }
            .pointerInput(area) {
                if (area != null) detectTransformGestures { point, pan, zoom, _ ->
                    view?.let { view = area.move(it, point.x, point.y, pan.x, pan.y, zoom) }
                }
            }
            .layout { measurable, constraints ->
                val frame = view
                val width = frame?.width ?: constraints.maxWidth
                val height = frame?.height ?: constraints.maxHeight
                val surface = measurable.measure(Constraints.fixed(width, height))
                layout(constraints.maxWidth, constraints.maxHeight) {
                    surface.place(frame?.left ?: 0, frame?.top ?: 0)
                }
            }, observer)
        if (preview && call.camera) VideoTile(graphics, engine.outgoing, true,
            Modifier.align(Alignment.TopEnd).fillMaxWidth(0.24f).aspectRatio(3f / 4f))
        if (controls) Surface(Modifier.align(Alignment.BottomCenter).fillMaxWidth()) {
            Row(Modifier.horizontalScroll(rememberScrollState()).padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Button(onClick = restore) { Text(stringResource(R.string.call_restore)) }
                TextButton(enabled = area != null, onClick = { view = area?.fit() }) {
                    Text(stringResource(R.string.call_fit))
                }
                TextButton(enabled = area?.supportsActual == true, onClick = { view = area?.actual() }) {
                    Text(stringResource(R.string.call_actual))
                }
                if (call.camera) TextButton(onClick = { preview = !preview }) {
                    Text(stringResource(if (preview) R.string.call_hide_self else R.string.call_show_self))
                }
            }
        }
    }
}
