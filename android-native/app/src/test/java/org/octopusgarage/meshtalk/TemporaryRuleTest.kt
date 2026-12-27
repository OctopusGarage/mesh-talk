package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.TemporaryRule

class TemporaryRuleTest {
    @Test fun lifetimeInputConvertsCompleteUnitsWithoutOverflowOrRounding() {
        assertEquals(4320u, Interval("3", TimeUnitChoice.DAYS).minutes())
        assertEquals(525600u, Interval("8760", TimeUnitChoice.HOURS).minutes())
        assertNull(Interval("8761", TimeUnitChoice.HOURS).minutes())
        assertNull(Interval("99999999999", TimeUnitChoice.DAYS).minutes())
        assertNull(Interval("", TimeUnitChoice.MINUTES).minutes())
        assertNull(Interval("0", TimeUnitChoice.MINUTES).minutes())
        for (minutes in listOf(1u, 1440u, 1501u, 4320u, 525600u)) {
            assertEquals(minutes, Interval.from(minutes).minutes())
        }
    }

    @Test fun lifetimeModesNeverMixAndAlwaysRecheckTheCurrentClock() {
        val idle = LifetimeInput.open(null, 1000)
        assertEquals(TemporaryRule(4320u, null, null), idle.rule(1000))
        val capped = idle.copy(capped = true, limit = Interval.from(4319u))
        assertNull(capped.rule(1000))
        assertEquals(TemporaryRule(null, 4320u, null), capped.copy(mode = LifetimeMode.FIXED).rule(1000))
        val until = idle.copy(mode = LifetimeMode.UNTIL, until = 1200L)
        assertEquals(TemporaryRule(null, null, 1200uL), until.rule(1199L))
        assertNull(until.rule(1200L))
        assertNull(until.copy(until = 365L * 86400000 + 1).rule(0L))
        val original = TemporaryRule(1441u, 4320u, null)
        assertEquals(original, LifetimeInput.open(original, 1000).rule(1000))
    }
}
