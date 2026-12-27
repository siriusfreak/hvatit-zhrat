package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ScanCursorTest {
    @Test
    fun generationRoundTripsWithAnyVersionString() {
        val c = ScanCursor.Generation("1.2:3/x y+z==", 4711, 42)
        assertEquals(c, ScanCursor.decode(c.encode()))
        val complete = ScanCursor.Generation("v", 7)
        assertEquals(ScanCursor.COMPLETE, complete.lastId)
        assertEquals(complete, ScanCursor.decode(complete.encode()))
    }

    @Test
    fun addedRoundTrips() {
        val c = ScanCursor.Added(1_735_000_000, setOf(42, 7, 1000))
        assertEquals("d2:1735000000:7,42,1000", c.encode())
        assertEquals(c, ScanCursor.decode(c.encode()))
        val empty = ScanCursor.Added(5)
        assertEquals("d2:5:", empty.encode())
        assertEquals(empty, ScanCursor.decode(empty.encode()))
    }

    @Test
    fun cursorsOfTheFirstVersionStillDecode() {
        // g1 was GENERATION_ADDED: as a GENERATION_MODIFIED bound it returns at least what it had not.
        val v = java.util.Base64.getUrlEncoder().withoutPadding().encodeToString("v1".toByteArray())
        assertEquals(ScanCursor.Generation("v1", 270, ScanCursor.COMPLETE), ScanCursor.decode("g1:$v:270"))
        // d1 was (DATE_ADDED, _ID): its last second is read again.
        assertEquals(ScanCursor.Added(1_734_999_999), ScanCursor.decode("d1:1735000000:42"))
        assertEquals(ScanCursor.Added(0), ScanCursor.decode("d1:0:0"))
    }

    @Test
    fun emptyForeignOrDamagedCursorsDecodeToNull() {
        for (
            s in listOf(
                null, "", "  ", "x", "g1:", "g1:abc", "g2:YQ:1", "g2:YQ:1:-2", "g2:YQ:a:1", "g2:%%:1:1", "d1:a:1",
                "d1:1:-1", "g1:YQ:-5", "d1:1:2:3", "d2:1", "d2:-1:", "d2:1:a", "d2:1:1,,2", "d2:1:-3", "x9:1:2",
            )
        ) {
            assertNull("'$s'", ScanCursor.decode(s))
        }
    }
}
