package org.octopusgarage.meshtalk

import android.os.Build
import android.os.SystemClock
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import java.util.UUID
import kotlinx.coroutines.*

internal class CallSketch(val account: String, val name: String, val marks: List<BoardMark>)

@Composable
internal fun PreviousSketch(sketch: CallSketch, calls: DirectCalls, files: AttachmentController) {
    var visible by remember(sketch) { mutableStateOf(false) }
    TextButton(onClick = { visible = true }) { Text(stringResource(R.string.board_previous), maxLines = 1) }
    if (visible) SketchPreview(sketch, files, { calls.sketch === sketch }, { visible = false }) {
        calls.discard(sketch)
    }
}

@Composable
internal fun BoardControls(call: CallView, calls: DirectCalls, files: AttachmentController) {
    val board = call.board
    var visible by remember(board.id) { mutableStateOf(false) }
    var exporting by remember(board.id) { mutableStateOf<CallSketch?>(null) }
    fun act(action: CallBoard.() -> Unit) = calls.boardAction(call, action)
    if (board.lost) Text(stringResource(R.string.board_lost), color = MaterialTheme.colorScheme.error)
    when (board.phase) {
        BoardPhase.Offline -> return
        BoardPhase.Ready -> OutlinedButton(onClick = { act { invite(UUID.randomUUID().toString()) } }) {
            Text(stringResource(R.string.board_invite))
        }
        BoardPhase.Invited -> {
            Text(stringResource(R.string.board_invited))
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                TextButton(onClick = { act { decline() } }) { Text(stringResource(R.string.call_decline)) }
                Button(onClick = { act { accept() } }) { Text(stringResource(R.string.board_join)) }
            }
        }
        BoardPhase.Inviting -> {
            Text(stringResource(R.string.board_waiting))
            TextButton(onClick = { act { decline() } }) { Text(stringResource(R.string.cancel)) }
        }
        else -> {
            LaunchedEffect(board.phase) {
                if (board.phase == BoardPhase.Active) visible = true
            }
            OutlinedButton(onClick = { visible = true }) { Text(stringResource(R.string.board_title)) }
            if (visible && exporting == null) {
                BoardDialog({ visible = false }) {
                    if (board.lost) Text(stringResource(R.string.board_lost))
                    BoardCanvas(board, call.outgoing, call.name, ::act)
                    if (board.marks.isNotEmpty()) {
                        OutlinedButton(onClick = {
                            exporting = CallSketch(call.account, call.name, board.marks)
                        }) { Text(stringResource(R.string.board_export)) }
                    }
                    when (board.phase) {
                        BoardPhase.Active -> TextButton(onClick = { act { end() } }) {
                            Text(stringResource(R.string.board_end))
                        }
                        BoardPhase.Ended -> TextButton(onClick = { calls.dismissBoard(call) }) {
                            Text(stringResource(R.string.discard))
                        }
                        BoardPhase.Ending -> LinearProgressIndicator()
                        else -> Unit
                    }
                }
            }
        }
    }
    exporting?.let { selected ->
        SketchPreview(selected, files, {
            val current = calls.view
            current?.phase == CallPhase.Live && current.lifetime === call.lifetime && current.account == call.account &&
                current.board.id == board.id
        }, { exporting = null })
    }
}

@Composable
private fun BoardDialog(close: () -> Unit, enabled: Boolean = true, content: @Composable ColumnScope.() -> Unit) {
    Dialog(onDismissRequest = { if (enabled) close() }, properties = DialogProperties(
        usePlatformDefaultWidth = false, securePolicy = androidx.compose.ui.window.SecureFlagPolicy.SecureOn,
    )) {
        Surface(Modifier.fillMaxSize(), color = MaterialTheme.colorScheme.surface) {
            Column(
                Modifier.safeDrawingPadding().imePadding().verticalScroll(rememberScrollState()).padding(12.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.board_title), Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
                    TextButton(enabled = enabled, onClick = close) { Text(stringResource(R.string.close)) }
                }
                content()
            }
        }
    }
}

@Composable
private fun SketchPreview(
    sketch: CallSketch, files: AttachmentController, current: () -> Boolean, close: () -> Unit,
    discard: (() -> Unit)? = null,
) {
    var busy by remember(sketch) { mutableStateOf(false) }
    var png by remember(sketch) { mutableStateOf<EditedPhoto?>(null) }
    var result by remember(sketch) { mutableStateOf<Int?>(null) }
    var sent by remember(sketch) { mutableStateOf(false) }
    var saved by remember(sketch) { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val resolver = LocalContext.current.contentResolver
    fun run(work: suspend () -> Unit) {
        if (busy || !current()) return
        busy = true
        result = null
        scope.launch {
            try { work() }
            catch (cancel: CancellationException) { throw cancel }
            catch (_: Exception) { result = R.string.board_error }
            finally { busy = false }
        }
    }
    LaunchedEffect(sketch) {
        run { png = withContext(Dispatchers.Default) { BoardPicture(sketch.marks).png() } }
    }
    BoardDialog(close, !busy) {
        IdentityText(sketch.name, sketch.account)
        val picture = png
        if (picture != null) {
            Image(picture.preview.asImageBitmap(), stringResource(R.string.board_title),
                Modifier.fillMaxWidth().aspectRatio(16f / 9))
            Button(enabled = !busy && !sent, onClick = {
                run {
                    if (current()) {
                        result = files.sendSketch(sketch, picture)
                        sent = true
                    }
                }
            }) { Text(stringResource(R.string.board_send)) }
            if (Build.VERSION.SDK_INT >= 29) {
                OutlinedButton(enabled = !busy && !saved, onClick = {
                    run {
                        if (current()) {
                            withContext(Dispatchers.IO) { resolver.saveBoardPng(picture) }
                            saved = true
                            result = R.string.file_saved
                        }
                    }
                }) { Text(stringResource(R.string.board_save)) }
            }
        }
        if (busy) LinearProgressIndicator()
        result?.let { Text(stringResource(it)) }
        if (discard != null) TextButton(enabled = !busy, onClick = discard) { Text(stringResource(R.string.discard)) }
    }
}

private val boardColors = listOf("#172B4D", "#D42B36", "#1769CC", "#087F50")
private val tools = listOf("pen" to R.string.photo_pen, "arrow" to R.string.photo_arrow, "text" to R.string.photo_text)

@Composable
private fun BoardCanvas(state: BoardState, outgoing: Boolean, peer: String, action: (CallBoard.() -> Unit) -> Unit) {
    val picture = remember(state.marks) { BoardPicture(state.marks) }
    val current by rememberUpdatedState(action)
    val enabled = state.phase == BoardPhase.Active
    val author = if (outgoing) "caller" else "callee"
    val count = state.marks.count { it.author == author }
    val caption = stringResource(R.string.board_objects, state.marks.size)
    var tool by remember { mutableStateOf("pen") }
    var ink by remember { mutableIntStateOf(0) }
    var label by remember { mutableStateOf("") }
    var local by remember { mutableStateOf<BoardDrawing?>(null) }
    val color = boardColors[ink]
    val active = enabled && count < AUTHOR_MARKS
    var inspected by remember(state.id) { mutableStateOf<String?>(null) }
    val index = state.marks.indexOfFirst { it.id == inspected }
    if (enabled) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            for ((kind, title) in tools) {
                FilterChip(selected = tool == kind, enabled = active, onClick = { tool = kind },
                    label = { Text(stringResource(title)) })
            }
        }
        if (tool == "text") {
            OutlinedTextField(label, { if (it.length <= 256) label = it }, singleLine = true,
                label = { Text(stringResource(R.string.photo_text)) }, modifier = Modifier.fillMaxWidth())
            TextButton(enabled = active && label.isNotBlank(), onClick = {
                val text = BoardDrawing("text", color, 6.0, listOf(BoardPoint(800.0, 450.0)), label)
                action { commit(text) }
            }) { Text(stringResource(R.string.board_center)) }
        }
    }
    Canvas(Modifier.fillMaxWidth().aspectRatio(16f / 9).semantics { contentDescription = caption }
        .pointerInput(active, tool, label, color) {
            if (!active || (tool == "text" && label.isBlank())) return@pointerInput
            fun point(at: Offset) = BoardPoint(
                (at.x / size.width * BOARD_WIDTH).coerceIn(0f, BOARD_WIDTH.toFloat()).toDouble(),
                (at.y / size.height * BOARD_HEIGHT).coerceIn(0f, BOARD_HEIGHT.toFloat()).toDouble(),
            )
            try {
                awaitEachGesture {
                    val down = awaitFirstDown()
                    down.consume()
                    val first = point(down.position)
                    var next = BoardDrawing(tool, color, 6.0, listOf(first), label.takeIf { tool == "text" })
                    var last = 0L
                    if (tool != "arrow") local = next
                    while (true) {
                        val event = awaitPointerEvent()
                        val change = event.changes.singleOrNull { it.id == down.id }
                        if (event.changes.size > 1 || change == null || change.isConsumed) {
                            current { preview(null, 0) }
                            break
                        }
                        change.consume()
                        val end = point(change.position)
                        next = when {
                            tool == "text" -> next.copy(points = listOf(end))
                            tool == "arrow" -> next.copy(points = listOf(first, end))
                            else -> next.extend(end)
                        }
                        if (!change.pressed) {
                            val finished = next
                            current { commit(finished) }
                            break
                        }
                        local = next
                        val now = SystemClock.elapsedRealtime()
                        if (now - last >= 50) {
                            last = now
                            val partial = next
                            current { preview(partial, now) }
                        }
                    }
                    local = null
                }
            } finally {
                local = null
                current { preview(null, 0) }
            }
        }) {
        drawIntoCanvas { picture.draw(it.nativeCanvas, size.width, size.height, local, state.preview, index) }
    }
    Text(caption, style = MaterialTheme.typography.bodySmall)
    if (enabled && count >= AUTHOR_MARKS) Text(stringResource(R.string.board_full))
    else if (state.rejected) Text(stringResource(R.string.board_rejected), color = MaterialTheme.colorScheme.error)
    if (state.marks.isNotEmpty()) {
        FilterChip(selected = index >= 0, onClick = {
            inspected = if (index >= 0) null else state.marks.last().id
        }, label = { Text(stringResource(R.string.board_inspect)) })
        if (index >= 0) {
            val mark = state.marks[index]
            val name = if (mark.author == author) stringResource(R.string.board_own) else peer
            val toolName = stringResource(tools.first { it.first == mark.drawing.kind }.second)
            Text(listOfNotNull("${index + 1} / ${state.marks.size}", name, toolName, mark.drawing.text).joinToString(" · "))
            Row {
                TextButton(enabled = index > 0, onClick = { inspected = state.marks[index - 1].id }) {
                    Text(stringResource(R.string.previous_match))
                }
                TextButton(enabled = index < state.marks.lastIndex, onClick = { inspected = state.marks[index + 1].id }) {
                    Text(stringResource(R.string.next_match))
                }
            }
        }
    }
    if (enabled) {
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            OutlinedButton(enabled = active, onClick = { ink = (ink + 1) % boardColors.size }) {
                Box(Modifier.size(16.dp).background(Color(android.graphics.Color.parseColor(color))))
                Spacer(Modifier.width(8.dp))
                Text(stringResource(R.string.photo_color))
            }
            TextButton(enabled = count > 0, onClick = { action { undo() } }) {
                Text(stringResource(R.string.photo_undo))
            }
        }
    }
}
