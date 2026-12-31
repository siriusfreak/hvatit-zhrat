package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ShakeDetectorTest {
    private val ms = 1_000_000L

    @Test
    fun aShakeIsFourFastSamplesOverAQuarterSecond() {
        var shakes = 0
        val d = ShakeDetector(onShake = { shakes++ })
        assertFalse(d.add(0, true))
        assertFalse(d.add(80 * ms, true))
        assertFalse(d.add(160 * ms, true))
        assertTrue(d.add(260 * ms, true))
        assertEquals(1, shakes)
    }

    @Test
    fun aPocketBumpIsNoShake() {
        val d = ShakeDetector(onShake = {})
        // Two hard bumps among calm samples: under three quarters accelerating.
        val fast = listOf(true, false, false, true, false, false, false, false)
        fast.forEachIndexed { i, f -> assertFalse(d.add(i * 60 * ms, f)) }
    }

    @Test
    fun afterAShakeItKeepsQuietForThreeSeconds() {
        var shakes = 0
        val d = ShakeDetector(onShake = { shakes++ })
        var t = 0L
        repeat(5) { d.add(t, true); t += 80 * ms }
        assertEquals(1, shakes)
        repeat(10) { d.add(t, true); t += 80 * ms }
        assertEquals("within the quiet", 1, shakes)
        t += 3_000 * ms
        repeat(5) { d.add(t, true); t += 80 * ms }
        assertEquals(2, shakes)
    }
}
