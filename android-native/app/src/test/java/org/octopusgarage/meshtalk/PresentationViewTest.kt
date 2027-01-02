package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class PresentationViewTest {
    @Test fun fittingAndActualSizeHaveDifferentBounds() {
        val stage = PresentationArea(960, 720, VideoPixels(1920, 1080))
        assertEquals(PresentationView(960, 540, 0, 90), stage.fit())
        val actual = stage.actual()
        assertEquals(PresentationView(1920, 1080, -480, -180), actual)
        assertEquals(PresentationView(1920, 1080, 0, -360), stage.move(actual, 0f, 0f, 9999f, -9999f, 1f))
        val fit = stage.fit()
        assertEquals(fit, stage.move(fit, 0f, 0f, 500f, -300f, 0.01f))
    }

    @Test fun pinchKeepsThePixelUnderTheFingerAndLimitsOverscroll() {
        val stage = PresentationArea(320, 180, VideoPixels(1280, 720))
        val zoom = stage.move(stage.fit(), 80f, 45f, 0f, 0f, 2f)
        assertEquals(PresentationView(640, 360, -80, -45), zoom)
        assertEquals(zoom, stage.move(zoom, 0f, 0f, 1f, Float.NaN, 2f))
        val huge = stage.move(zoom, 300f, 170f, 0f, 0f, 100f)
        assertTrue(huge.width in 1280..4096)
        assertTrue(huge.left in (320 - huge.width)..0)
        assertTrue(huge.top in (180 - huge.height)..0)
    }

    @Test fun rotationAndSmallFeedsPreserveAspectRatio() {
        assertEquals(VideoPixels(480, 640), VideoPixels.oriented(640, 480, 270))
        assertEquals(VideoPixels(640, 480), VideoPixels.oriented(640, 480, 180))
        assertNull(VideoPixels.oriented(0, 480, 0))
        assertNull(VideoPixels.oriented(Int.MAX_VALUE, 480, 0))
        val stage = PresentationArea(720, 1280, VideoPixels(320, 240))
        assertEquals(PresentationView(720, 540, 0, 370), stage.fit())
        assertEquals(PresentationView(320, 240, 200, 520), stage.actual())
        val reduced = PresentationArea(720, 1280, VideoPixels(7680, 4320))
        assertFalse(reduced.supportsActual)
        assertEquals(reduced.fit(), reduced.actual())
    }
}
