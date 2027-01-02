package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class CapturePermitTest {
    @Test fun aRealVisibleWindowCanCarryOnlyItsOwnActiveAttempt() {
        val permit = CapturePermit()
        val first = checkNotNull(permit.ask(true))
        assertFalse(permit.attach("stale"))
        assertTrue(permit.attach(first))
        assertFalse(permit.floating)
        assertTrue(permit.grant(first))
        assertTrue(permit.floating)
        assertTrue(permit.promote(first))
        assertTrue(permit.started(first))
        assertTrue(permit.floating)
        assertFalse(permit.hide("stale"))
        assertTrue(permit.floating)
        assertTrue(permit.hide(first))
        assertFalse(permit.floating)
        assertTrue(permit.cancel(first))
        assertTrue(permit.finish(first))
        val next = checkNotNull(permit.ask(false))
        assertFalse(permit.attach(first))
        assertTrue(permit.grant(next))
        assertFalse(permit.floating)
    }

    @Test fun anOldResultOrStopCannotPromoteOrRevokeANewShare() {
        val permits = CapturePermit()
        val first = checkNotNull(permits.ask(camera = true))
        assertNull(permits.ask(true))
        assertFalse(permits.promote(first))
        assertTrue(permits.cancel(first))
        val fresh = checkNotNull(permits.ask(camera = false))
        assertNotEquals(first, fresh)
        assertFalse(permits.grant(first))
        assertFalse(permits.cancel(first))
        assertTrue(permits.grant(fresh))
        assertFalse(permits.grant(fresh))
        assertFalse(permits.started(fresh))
        assertFalse(permits.promote(first))
        assertTrue(permits.promote(fresh))
        assertFalse(permits.promote(fresh))
        assertTrue(permits.started(fresh))
        assertFalse(permits.cancel(first))
        assertFalse(permits.camera)
        assertTrue(permits.cancel(fresh))
        assertEquals(CapturePhase.Stopping, permits.phase)
        assertFalse(permits.started(fresh))
        assertNull(permits.ask(true))
        assertFalse(permits.finish(first))
        assertTrue(permits.finish(fresh))
        assertNotNull(permits.ask(true))
    }

    @Test fun cancellationBeforeActivationRetiresAnyPendingGrant() {
        for (step in 0..3) {
            val permit = CapturePermit()
            val key = checkNotNull(permit.ask(true))
            if (step >= 1) assertTrue(permit.grant(key))
            if (step >= 2) assertTrue(permit.promote(key))
            if (step >= 3) assertTrue(permit.started(key))
            assertTrue(permit.cancel(key))
            assertFalse(permit.promote(key))
            assertFalse(permit.cancel(key))
            if (step >= 2) {
                assertTrue(permit.camera)
                assertTrue(permit.finish(key))
            }
            assertEquals(CapturePhase.Off, permit.phase)
            assertNull(permit.key)
        }
    }

    @Test fun onlyTheCurrentShareCanFinishAndCloseIsTerminal() {
        val permit = CapturePermit()
        val key = checkNotNull(permit.ask(false))
        permit.grant(key)
        permit.promote(key)
        permit.close()
        assertNull(permit.ask(true))
        assertFalse(permit.started(key))
        assertFalse(permit.finish(key))
        assertNull(permit.key)
    }

    @Test fun displayResizingIsBoundedEvenAndPreservesOrientation() {
        assertEquals(SharePixels(720, 1280), SharePixels.fit(1440, 2560))
        assertEquals(SharePixels(1280, 720), SharePixels.fit(1920, 1080))
        assertEquals(SharePixels(640, 480), SharePixels.fit(641, 481))
        assertNull(SharePixels.fit(0, 420))
        assertNull(SharePixels.fit(480, -1))
        assertNull(SharePixels.fit(Int.MAX_VALUE, 540))
    }
}
