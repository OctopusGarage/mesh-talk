package org.octopusgarage.meshtalk

import android.view.TextureView
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView

@Composable
internal fun VideoControls(playback: VideoPlayback) {
    key(playback) {
        val position = playback.position
        val aspect = position?.aspect ?: (16f / 9f)
        Box(Modifier.fillMaxWidth().heightIn(max = 360.dp), contentAlignment = Alignment.Center) {
            AndroidView(
                factory = { context -> TextureView(context).apply { surfaceTextureListener = playback } },
                modifier = Modifier.aspectRatio(aspect),
            )
            if (position == null) CircularProgressIndicator()
        }
        if (position != null) {
            var scrub by remember { mutableStateOf<Float?>(null) }
            val here = scrub ?: position.position.toFloat()
            Slider(
                value = here, onValueChange = { scrub = it },
                valueRange = 0f..position.duration.toFloat(),
                onValueChangeFinished = {
                    scrub?.let { playback.seek(it.toInt()) }
                    scrub = null
                },
            )
            Text("${videoTime(here.toInt())} / ${videoTime(position.duration)}")
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (position != null) {
                Button(onClick = { playback.toggle() }) {
                    Text(stringResource(if (position.playing) R.string.video_pause else R.string.video_play))
                }
            }
            OutlinedButton(onClick = playback::stop) { Text(stringResource(R.string.voice_stop)) }
        }
    }
}

private fun videoTime(ms: Int): String =
    "${ms / 60000}:${(ms / 1000 % 60).toString().padStart(2, '0')}"
