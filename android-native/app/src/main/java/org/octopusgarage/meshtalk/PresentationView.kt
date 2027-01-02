package org.octopusgarage.meshtalk

import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

internal data class VideoPixels(val width: Int, val height: Int) {
    companion object {
        fun oriented(width: Int, height: Int, rotation: Int): VideoPixels? {
            if (width !in 1..16384 || height !in 1..16384) return null
            return when (rotation) {
                0, 180 -> VideoPixels(width, height)
                90, 270 -> VideoPixels(height, width)
                else -> null
            }
        }
    }
}

internal data class PresentationView(val width: Int, val height: Int, val left: Int, val top: Int)

// Viewport and incoming frame are device pixels. A changed surface or
// rotated source gets a fresh fit. Panning cannot leave a blank edge.
internal data class PresentationArea(val width: Int, val height: Int, val video: VideoPixels) {
    init {
        require(width > 0 && height > 0 && video.width > 0 && video.height > 0)
    }

    private val longest = max(video.width, video.height)
    private val fitScale = min(width.toFloat() / video.width, height.toFloat() / video.height)
    val supportsActual = longest <= 4096
    private val maximum = min(max(4096f / longest, fitScale), max(1f, 4f * fitScale))
    private val minimum = if (supportsActual) min(1f, fitScale) else fitScale

    fun fit() = center(fitScale)
    fun actual() = if (supportsActual) center(1f) else fit()

    private fun center(scale: Float): PresentationView {
        val w = max(1, (video.width * scale).roundToInt())
        val h = max(1, (video.height * scale).roundToInt())
        return PresentationView(w, h, (width - w) / 2, (height - h) / 2)
    }

    fun move(
        current: PresentationView, x: Float, y: Float, dx: Float, dy: Float, factor: Float,
    ): PresentationView {
        if (!x.isFinite() || !y.isFinite() || !dx.isFinite() || !dy.isFinite() ||
            !factor.isFinite() || factor <= 0f) return current
        val scale = max(current.width, current.height).toFloat() / longest
        val next = center((scale * factor).coerceIn(minimum, maximum))
        fun position(pointer: Float, delta: Float, start: Int, from: Int, to: Int, available: Int): Int {
            if (to <= available) return (available - to) / 2
            val edge = pointer + delta - (pointer - start) * (to.toFloat() / from)
            return if (edge.isFinite()) edge.roundToInt().coerceIn(available - to, 0) else 0
        }
        return next.copy(
            left = position(x, dx, current.left, current.width, next.width, width),
            top = position(y, dy, current.top, current.height, next.height, height),
        )
    }
}
