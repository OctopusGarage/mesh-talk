package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import java.io.ByteArrayOutputStream
import kotlin.math.*

internal data class EditedPhoto(val bytes: ByteArray, val preview: Bitmap)

// Use the same drawing code for the scaled preview and the exported image.
// Each step owns coordinates from its input frame. Apply later crops and
// rotations to earlier marks as well as to the original pixels.
internal class PhotoEdit(
    val source: Bitmap,
    val draft: PhotoDraft = PhotoDraft(source.width, source.height),
) {
    fun draw(canvas: Canvas) {
        val frame = draft.frame
        val saved = canvas.save()
        try {
            canvas.clipRect(0, 0, frame.width, frame.height)
            canvas.drawColor(Color.WHITE)
            drawThrough(canvas, draft.steps.lastIndex)
        } finally {
            canvas.restoreToCount(saved)
        }
    }

    private fun drawThrough(canvas: Canvas, index: Int) {
        if (index < 0) {
            canvas.drawBitmap(source, null, RectF(0f, 0f, source.width.toFloat(), source.height.toFloat()),
                Paint(Paint.FILTER_BITMAP_FLAG))
            return
        }
        val step = draft.steps[index]
        val save = canvas.save()
        when (step.tool) {
            PhotoTool.Rotate -> {
                canvas.translate(step.output.width.toFloat(), 0f)
                canvas.rotate(90f)
            }
            PhotoTool.Crop -> canvas.translate(-step.left.toFloat(), -step.top.toFloat())
            else -> Unit
        }
        drawThrough(canvas, index - 1)
        canvas.restoreToCount(save)
        if (step.tool != PhotoTool.Crop && step.tool != PhotoTool.Rotate) drawMark(canvas, step)
    }

    fun finish(): EditedPhoto {
        require(draft.steps.isNotEmpty())
        val frame = draft.frame
        val target = Bitmap.createBitmap(frame.width, frame.height, Bitmap.Config.ARGB_8888)
        val bytes = try {
            draw(Canvas(target))
            ByteArrayOutputStream().use {
                check(target.compress(Bitmap.CompressFormat.JPEG, 94, it))
                it.toByteArray()
            }
        } finally {
            target.recycle()
        }
        return EditedPhoto(bytes, AvatarImage.preview(bytes))
    }
}

private fun drawMark(canvas: Canvas, step: PhotoStep) {
    val w = step.input.width.toFloat()
    val h = step.input.height.toFloat()
    val first = step.points.first()
    val last = step.points.last()
    val x = first.x * w
    val y = first.y * h
    val endX = last.x * w
    val endY = last.y * h
    val rect = RectF(min(x, endX), min(y, endY), max(x, endX), max(y, endY))
    val paint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = step.ink
        strokeWidth = max(2f, max(w, h) / 145f)
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
        style = Paint.Style.STROKE
    }
    when (step.tool) {
        PhotoTool.Pen -> {
            if (step.points.size == 1) canvas.drawPoint(x, y, paint)
            else {
                val path = Path().apply {
                    moveTo(x, y)
                    for (point in step.points.drop(1)) lineTo(point.x * w, point.y * h)
                }
                canvas.drawPath(path, paint)
            }
        }
        PhotoTool.Box -> canvas.drawRect(rect, paint)
        PhotoTool.Ellipse -> canvas.drawOval(rect, paint)
        PhotoTool.Cover -> {
            paint.color = Color.BLACK
            paint.style = Paint.Style.FILL
            paint.isAntiAlias = false
            canvas.drawRect(floor(rect.left), floor(rect.top), ceil(rect.right), ceil(rect.bottom), paint)
        }
        PhotoTool.Arrow -> {
            canvas.drawLine(x, y, endX, endY, paint)
            val angle = atan2(endY - y, endX - x)
            val length = paint.strokeWidth * 5f
            for (side in listOf(-1, 1)) {
                val dir = angle + side * PI.toFloat() / 6f
                canvas.drawLine(endX, endY, endX - length * cos(dir), endY - length * sin(dir), paint)
            }
        }
        PhotoTool.Text -> {
            paint.style = Paint.Style.FILL
            paint.textSize = max(12f, max(w, h) / 18f)
            canvas.drawText(step.label, x, y - paint.ascent(), paint)
        }
        else -> Unit
    }
}
