package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class PhotoDraftTest {
    private val first = PhotoDraft(800, 600)
    private val drag = listOf(PhotoPoint(0.8f, 0.9f), PhotoPoint(0.2f, 0.1f))

    @Test fun cropIsNormalizedToTheCurrentFrameAndUndoReversesRotation() {
        val turned = first.applyEdit(PhotoTool.Rotate)
        assertEquals(PhotoFrame(600, 800), turned.frame)
        val cropped = turned.applyEdit(PhotoTool.Crop, drag)
        assertEquals(PhotoFrame(360, 640), cropped.frame)
        assertEquals(PhotoFrame(640, 360), cropped.applyEdit(PhotoTool.Rotate).frame)
        assertEquals(turned, cropped.undo())
        assertEquals(first, turned.undo())
        assertEquals(first, first.undo())
    }

    @Test fun tinyCropAndInvalidGeometryNeverDestroyTheCurrentSelection() {
        for (points in listOf(emptyList(), listOf(drag.first()), listOf(drag.first(), drag.first()),
            listOf(drag.first(), PhotoPoint(Float.NaN, 0f)),
            listOf(drag.first(), PhotoPoint(1.1f, 0.8f)))) {
            assertSame(first, first.applyEdit(PhotoTool.Crop, points))
        }
        assertSame(first, first.applyEdit(PhotoTool.Text, drag, label = "    "))
        assertSame(first, first.applyEdit(PhotoTool.Text, drag, label = "a".repeat(121)))
        assertSame(first, first.applyEdit(PhotoTool.Pen, List(257) { drag.first() }))
    }

    @Test fun repeatedGesturesHaveABoundedUndoHistoryAndCannotEvictRedactions() {
        val last = (1..32).fold(first) { state, _ -> state.applyEdit(PhotoTool.Cover, drag) }
        assertEquals(32, last.steps.size)
        assertSame(last, last.applyEdit(PhotoTool.Rotate))
        assertEquals(31, last.undo().steps.size)
    }
}
