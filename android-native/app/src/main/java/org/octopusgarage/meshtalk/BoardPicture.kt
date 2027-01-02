package org.octopusgarage.meshtalk

import android.content.ContentResolver
import android.content.ContentValues
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.net.Uri
import android.provider.MediaStore
import java.io.ByteArrayOutputStream
import kotlin.coroutines.coroutineContext
import kotlin.math.*
import kotlinx.coroutines.ensureActive

// Canvas and PNG export use exactly the same desktop coordinate space.
// Only committed marks can enter a preview selected for export.
internal class BoardPicture(marks: List<BoardMark>) {
    private val objects = marks.map { Ink(it.drawing) }

    fun draw(
        canvas: Canvas, width: Float, height: Float, local: BoardDrawing? = null,
        remote: BoardDrawing? = null, inspected: Int = -1,
    ) {
        val before = canvas.save()
        try {
            canvas.scale(width / BOARD_WIDTH, height / BOARD_HEIGHT)
            canvas.clipRect(0, 0, BOARD_WIDTH, BOARD_HEIGHT)
            canvas.drawColor(Color.WHITE)
            for (mark in objects) mark.draw(canvas)
            remote?.let { Ink(it).draw(canvas) }
            local?.let { Ink(it).draw(canvas) }
            objects.getOrNull(inspected)?.locate(canvas)
        } finally {
            canvas.restoreToCount(before)
        }
    }

    fun png(): EditedPhoto {
        val image = Bitmap.createBitmap(BOARD_WIDTH, BOARD_HEIGHT, Bitmap.Config.ARGB_8888)
        draw(Canvas(image), BOARD_WIDTH.toFloat(), BOARD_HEIGHT.toFloat())
        val bytes = ByteArrayOutputStream()
        check(image.compress(Bitmap.CompressFormat.PNG, 100, bytes))
        return EditedPhoto(bytes.toByteArray(), image)
    }

    private class Ink(val mark: BoardDrawing) {
        private val start = mark.points.first()
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
            strokeJoin = Paint.Join.ROUND
            strokeCap = Paint.Cap.ROUND
            color = Color.parseColor(mark.color)
            strokeWidth = mark.width.toFloat()
            textSize = 32f
            if (mark.points.size > 1) style = Paint.Style.STROKE
        }
        private val path = Path().apply {
            moveTo(start.x.toFloat(), start.y.toFloat())
            for (i in 1 until mark.points.size) {
                val point = mark.points[i]
                lineTo(point.x.toFloat(), point.y.toFloat())
            }
            if (mark.kind == "arrow") {
                val end = mark.points.last()
                val angle = atan2(end.y - start.y, end.x - start.x)
                val size = min(hypot(end.x - start.x, end.y - start.y), max(18.0, mark.width * 4))
                for (side in intArrayOf(-1, 1)) {
                    val theta = angle + side * PI / 6
                    moveTo(end.x.toFloat(), end.y.toFloat())
                    lineTo((end.x - size * cos(theta)).toFloat(), (end.y - size * sin(theta)).toFloat())
                }
            }
        }
        private val bounds = android.graphics.RectF().apply {
            val points = mark.points
            set(points.minOf { it.x }.toFloat(), points.minOf { it.y }.toFloat(),
                points.maxOf { it.x }.toFloat(), points.maxOf { it.y }.toFloat())
        }

        fun locate(canvas: Canvas) {
            val box = android.graphics.RectF(bounds).apply { inset(-18f, -18f) }
            val outline = Paint(Paint.ANTI_ALIAS_FLAG).apply {
                style = Paint.Style.STROKE
                color = Color.WHITE
                strokeWidth = 12f
            }
            canvas.drawRect(box, outline)
            outline.strokeWidth = 6f
            outline.color = Color.rgb(31, 89, 218)
            canvas.drawRect(box, outline)
        }

        fun draw(canvas: Canvas) {
            val x = start.x.toFloat()
            val y = start.y.toFloat()
            val label = mark.text
            when {
                label != null -> {
                    val limit = BOARD_WIDTH - 16f
                    paint.textScaleX = 1f
                    val width = paint.measureText(label)
                    if (width > limit) paint.textScaleX = limit / width
                    val left = x.coerceIn(8f, (BOARD_WIDTH - 8f - min(width, limit)).coerceAtLeast(8f))
                    val top = y.coerceIn(8f, BOARD_HEIGHT - 48f)
                    bounds.set(left, top, left + min(width, limit), top + 38f)
                    canvas.drawText(label, left, top - paint.ascent(), paint)
                }
                mark.points.size == 1 -> canvas.drawCircle(x, y, paint.strokeWidth / 2, paint)
                else -> canvas.drawPath(path, paint)
            }
        }
    }
}

@android.annotation.TargetApi(29)
internal suspend fun ContentResolver.saveBoardPng(picture: EditedPhoto): Uri {
    val values = ContentValues().apply {
        put(MediaStore.MediaColumns.DISPLAY_NAME, "Mesh-Talk-Whiteboard.png")
        put(MediaStore.MediaColumns.MIME_TYPE, "image/png")
        put(MediaStore.MediaColumns.IS_PENDING, 1)
    }
    val directory = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
    val entry = checkNotNull(insert(directory, values))
    var published = false
    try {
        checkNotNull(openOutputStream(entry, "w")).use { it.write(picture.bytes) }
        coroutineContext.ensureActive()
        values.clear()
        values.put(MediaStore.MediaColumns.IS_PENDING, 0)
        check(update(entry, values, null, null) == 1)
        published = true
        return entry
    } finally {
        if (!published) runCatching { delete(entry, null, null) }
    }
}
