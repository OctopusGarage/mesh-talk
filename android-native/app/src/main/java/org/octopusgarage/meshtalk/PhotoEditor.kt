package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlin.math.abs
import kotlin.math.min

private val colors = intArrayOf(0xfffa5151.toInt(), 0xff07c160.toInt(), 0xff10a8e5.toInt(), -1, 0xff222222.toInt())

private val PhotoTool.title get() = when (this) {
    PhotoTool.Crop -> R.string.photo_crop
    PhotoTool.Rotate -> R.string.photo_rotate
    PhotoTool.Cover -> R.string.photo_cover
    PhotoTool.Pen -> R.string.photo_pen
    PhotoTool.Arrow -> R.string.photo_arrow
    PhotoTool.Box -> R.string.photo_box
    PhotoTool.Ellipse -> R.string.photo_ellipse
    PhotoTool.Text -> R.string.photo_text
}

@Composable
internal fun PhotoEditor(
    source: Bitmap, cancel: () -> Unit, finish: (PhotoEdit) -> Unit,
) {
    var draft by remember(source) { mutableStateOf(PhotoDraft(source.width, source.height)) }
    var tool by remember { mutableStateOf(PhotoTool.Crop) }
    var menu by remember { mutableStateOf(false) }
    var ink by remember { mutableIntStateOf(0) }
    var label by remember { mutableStateOf("") }
    val color = colors[ink]
    Text(stringResource(R.string.photo_hint), style = MaterialTheme.typography.bodySmall)
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box {
            OutlinedButton(onClick = { menu = true }, enabled = !draft.full) {
                Text(stringResource(tool.title) + " ▾")
            }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                for (choice in PhotoTool.entries) {
                    DropdownMenuItem(text = { Text(stringResource(choice.title)) }, onClick = {
                        menu = false
                        if (choice == PhotoTool.Rotate) draft = draft.applyEdit(choice)
                        else tool = choice
                    })
                }
            }
        }
        TextButton(onClick = { draft = draft.undo() }, enabled = draft.steps.isNotEmpty()) {
            Text(stringResource(R.string.photo_undo))
        }
    }
    if (tool != PhotoTool.Crop && tool != PhotoTool.Cover) {
        OutlinedButton(onClick = { ink = (ink + 1) % colors.size }) {
            Box(Modifier.size(16.dp).background(Color(color)))
            Spacer(Modifier.width(8.dp))
            Text(stringResource(R.string.photo_color))
        }
    }
    if (tool == PhotoTool.Text) {
        OutlinedTextField(label, { if (it.length <= 120) label = it }, singleLine = true,
            label = { Text(stringResource(R.string.photo_tap_text)) })
    }
    val frame = draft.frame
    var drag by remember(tool, draft, label, color) { mutableStateOf(emptyList<PhotoPoint>()) }
    Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
        Canvas(Modifier.heightIn(max = 360.dp).aspectRatio(frame.width.toFloat() / frame.height)
            .pointerInput(draft, tool, label, color) {
                if (draft.full) return@pointerInput
                fun point(p: Offset) = PhotoPoint((p.x / size.width).coerceIn(0f, 1f),
                    (p.y / size.height).coerceIn(0f, 1f))
                if (tool == PhotoTool.Text) {
                    detectTapGestures { draft = draft.applyEdit(tool, listOf(point(it)), color, label) }
                } else {
                    detectDragGestures(
                        onDragStart = { drag = listOf(point(it)) },
                        onDragCancel = { drag = emptyList() },
                        onDragEnd = {
                            draft = draft.applyEdit(tool, drag, color)
                            drag = emptyList()
                        },
                    ) { change, _ ->
                        change.consume()
                        val next = point(change.position)
                        drag = when {
                            drag.isEmpty() -> listOf(next)
                            tool != PhotoTool.Pen -> listOf(drag.first(), next)
                            drag.size >= 256 -> drag.dropLast(1) + next
                            else -> drag + next
                        }
                    }
                }
            }) {
            val visible = if (drag.isNotEmpty() && tool != PhotoTool.Crop) draft.applyEdit(tool, drag, color) else draft
            drawIntoCanvas {
                val canvas = it.nativeCanvas
                val saved = canvas.save()
                canvas.scale(size.width / frame.width, size.height / frame.height)
                PhotoEdit(source, visible).draw(canvas)
                canvas.restoreToCount(saved)
            }
            if (tool == PhotoTool.Crop && drag.size > 1) {
                val p = drag.first()
                val q = drag.last()
                val start = Offset(min(p.x, q.x) * size.width, min(p.y, q.y) * size.height)
                val bounds = Size(abs(p.x - q.x) * size.width, abs(p.y - q.y) * size.height)
                drawRect(Color.Black, start, bounds, style = Stroke(4.dp.toPx()))
                drawRect(Color.White, start, bounds, style = Stroke(2.dp.toPx()))
            }
        }
    }
    if (draft.full) Text(stringResource(R.string.photo_limit))
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        OutlinedButton(onClick = cancel) { Text(stringResource(R.string.cancel)) }
        Button(onClick = { finish(PhotoEdit(source, draft)) }, enabled = draft.steps.isNotEmpty()) {
            Text(stringResource(R.string.photo_apply))
        }
    }
}
