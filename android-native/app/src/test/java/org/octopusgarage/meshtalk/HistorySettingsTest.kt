package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class HistorySettingsTest {
    @Test fun keepAndCustomDurationsRoundTripWithCheckedArithmetic() {
        listOf(0u, 1u, 180u, 3600u, 86400u, 90u * 86400u, UInt.MAX_VALUE).forEach {
            assertEquals(it, HistoryPeriod.from(it).seconds)
        }
        assertEquals(HistoryUnit.Days, HistoryPeriod.from(86400u).unit)
        assertEquals(HistoryUnit.Hours, HistoryPeriod.from(7200u).unit)
        assertNull(HistoryPeriod("0", HistoryUnit.Days).seconds)
        assertNull(HistoryPeriod("-1", HistoryUnit.Minutes).seconds)
        assertNull(HistoryPeriod("3.5", HistoryUnit.Days).seconds)
        assertNull(HistoryPeriod("", HistoryUnit.Hours).seconds)
        assertNull(HistoryPeriod("4294967296", HistoryUnit.Seconds).seconds)
        assertNull(HistoryPeriod("49711", HistoryUnit.Days).seconds)
        assertEquals(4_294_944_000u, HistoryPeriod("49710", HistoryUnit.Days).seconds)
    }

    @Test fun onlyNewOrShorterLimitsRequireDeletionConfirmation() {
        assertTrue(shorterHistory(0u, 30u))
        assertTrue(shorterHistory(90u, 30u))
        assertFalse(shorterHistory(30u, 0u))
        assertFalse(shorterHistory(30u, 90u))
        assertFalse(shorterHistory(90u, 90u))
        assertFalse(shorterHistory(0u, 0u))
    }
}
