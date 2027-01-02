package org.octopusgarage.meshtalk

import kotlin.math.roundToInt

internal enum class PhotoTool { Crop, Rotate, Cover, Pen, Arrow, Box, Ellipse, Text }
internal data class PhotoPoint(val x: Float, val y: Float)
internal data class PhotoFrame(val width: Int, val height: Int)
internal data class PhotoStep(
    val tool: PhotoTool,
    val points: List<PhotoPoint>,
    val ink: Int,
    val label: String,
    val input: PhotoFrame,
    val output: PhotoFrame,
    val left: Int = 0,
    val top: Int = 0,
)

// Keep geometry and a bounded undo log, never one bitmap per action.
// Each gesture is relative to what was visible when the user drew it.
internal data class PhotoDraft(
    private val width: Int,
    private val height: Int,
    val steps: List<PhotoStep> = emptyList(),
) {
    val frame get() = steps.lastOrNull()?.output ?: PhotoFrame(width, height)
    val full get() = steps.size >= 32

    fun undo() = if (steps.isEmpty()) this else copy(steps = steps.dropLast(1))

    fun applyEdit(
        tool: PhotoTool, points: List<PhotoPoint> = emptyList(),
        ink: Int = 0xfffa5151.toInt(), label: String = "",
    ): PhotoDraft {
        if (full || points.size > 256 || (points.isEmpty() && tool != PhotoTool.Rotate) ||
            points.any { it.x !in 0f..1f || it.y !in 0f..1f }) return this
        val before = frame
        val step = PhotoStep(tool, points.toList(), ink, "", before, before)
        val next = when (tool) {
            PhotoTool.Rotate -> step.copy(output = PhotoFrame(before.height, before.width))
            PhotoTool.Text -> if (label.isBlank() || label.length > 120) return this
                else step.copy(label = label.trim())
            PhotoTool.Pen -> step
            else -> {
                val p = points.first()
                val q = points.last()
                val left = (minOf(p.x, q.x) * before.width).roundToInt()
                val top = (minOf(p.y, q.y) * before.height).roundToInt()
                val w = (maxOf(p.x, q.x) * before.width).roundToInt() - left
                val h = (maxOf(p.y, q.y) * before.height).roundToInt() - top
                if (tool == PhotoTool.Crop) {
                    if (minOf(w, h) < 16) return this
                    step.copy(output = PhotoFrame(w, h), left = left, top = top)
                } else {
                    if (maxOf(w, h) < 2 || (tool != PhotoTool.Arrow && minOf(w, h) < 2)) return this
                    step
                }
            }
        }
        return copy(steps = steps + next)
    }
}
