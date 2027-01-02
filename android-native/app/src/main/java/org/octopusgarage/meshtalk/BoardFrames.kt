package org.octopusgarage.meshtalk

import android.util.JsonReader
import android.util.JsonToken
import android.util.JsonWriter
import java.io.StringReader
import java.io.StringWriter

internal const val BOARD_CHANNEL = "mesh-talk.whiteboard.v1"
internal const val BOARD_STREAM = 2
internal const val BOARD_FRAME = 16 * 1024
private const val BUFFER = 128 * 1024L

internal fun BoardFrame.canSend(buffered: Long): Boolean {
    val content = kind == "add" || kind == "preview" && drawing != null
    return buffered in 0..(if (content) BUFFER - BOARD_FRAME else BUFFER)
}

// A fixed-depth reader copies only the agreed fields. Never infer a number
// from quoted text or turn a missing drawing into a clear-preview event.
internal fun decodeBoardFrame(bytes: ByteArray): BoardFrame? {
    if (bytes.size !in 1..BOARD_FRAME) return null
    return try {
        JsonReader(StringReader(bytes.decodeToString(throwOnInvalidSequence = true))).use { json ->
            var kind: String? = null
            var board: String? = null
            var drawing: BoardDrawing? = null
            var order: Long? = null
            var id: String? = null
            val fields = json.fields { name ->
                when (name) {
                    "kind" -> kind = json.string()
                    "board" -> board = if (json.nullValue()) null else json.string()
                    "drawing" -> drawing = if (json.nullValue()) null else json.drawing()
                    "order" -> {
                        val n = json.number()
                        order = n.toLong().also { require(n == it.toDouble() && it in 1..9007199254740991L) }
                    }
                    "id" -> id = json.string()
                    else -> json.skipValue()
                }
            }
            require(json.peek() == JsonToken.END_DOCUMENT)
            if (kind == "preview") require("drawing" in fields)
            BoardFrame(requireNotNull(kind), board, drawing, order, id)
        }
    } catch (_: Exception) {
        null
    }
}

private fun JsonReader.nullValue(): Boolean {
    if (peek() != JsonToken.NULL) return false
    nextNull()
    return true
}

private fun JsonReader.number(): Double {
    require(peek() == JsonToken.NUMBER)
    return nextDouble().also { require(it.isFinite()) }
}

private fun JsonReader.string(): String {
    require(peek() == JsonToken.STRING)
    return nextString()
}

private inline fun JsonReader.fields(read: (String) -> Unit): Set<String> {
    val seen = mutableSetOf<String>()
    beginObject()
    while (hasNext()) {
        val name = nextName()
        require(seen.add(name) && seen.size <= 16)
        read(name)
    }
    endObject()
    return seen
}

private fun JsonReader.drawing(): BoardDrawing {
    var kind: String? = null
    var color: String? = null
    var width: Double? = null
    var label: String? = null
    val points = mutableListOf<BoardPoint>()
    fields { name ->
        when (name) {
            "kind" -> kind = string()
            "color" -> color = string()
            "width" -> width = number()
            "text" -> label = string()
            "points" -> {
                beginArray()
                while (hasNext()) {
                    require(points.size < BOARD_POINTS)
                    var x: Double? = null
                    var y: Double? = null
                    fields { axis ->
                        when (axis) {
                            "x" -> x = number()
                            "y" -> y = number()
                            else -> skipValue()
                        }
                    }
                    points.add(BoardPoint(requireNotNull(x), requireNotNull(y)))
                }
                endArray()
            }
            else -> skipValue()
        }
    }
    val mark = BoardDrawing(requireNotNull(kind), requireNotNull(color), requireNotNull(width),
        points, label.takeIf { kind == "text" })
    return mark.also { require(it.valid()) }
}

internal fun BoardFrame.encode(): ByteArray? {
    val text = StringWriter()
    JsonWriter(text).use { json ->
        json.beginObject()
        json.name("kind").value(kind)
        json.name("board").value(board)
        id?.let { json.name("id").value(it) }
        order?.let { json.name("order").value(it) }
        if (drawing != null) {
            json.name("drawing").beginObject()
            json.name("kind").value(drawing.kind)
            json.name("color").value(drawing.color)
            json.name("width").value(drawing.width)
            drawing.text?.let { json.name("text").value(it) }
            json.name("points").beginArray()
            for (point in drawing.points) {
                json.beginObject().name("x").value(point.x).name("y").value(point.y).endObject()
            }
            json.endArray().endObject()
        } else if (kind == "preview") json.name("drawing").nullValue()
        json.endObject()
    }
    return text.toString().encodeToByteArray().takeIf { it.size <= BOARD_FRAME }
}
