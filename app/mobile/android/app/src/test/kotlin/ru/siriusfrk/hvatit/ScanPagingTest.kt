package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Random

class ScanPagingTest {
    /**
     * A MediaStore volume as the scanner's queries see it: other apps' pending rows are invisible, every change gets
     * a new generation (rows changed in one transaction share it), publishing moves GENERATION_MODIFIED only.
     */
    private class Volume {
        class R(val id: Long, val addedSec: Long, var modified: Long, var pending: Boolean)

        var generation = 0L
        val rows = mutableListOf<R>()
        private var nextId = 1L

        fun insert(addedSec: Long = 0, pending: Boolean = false): Long = insertBatch(1, addedSec, pending).single()

        /** One transaction: the rows share a generation. */
        fun insertBatch(n: Int, addedSec: Long = 0, pending: Boolean = false): List<Long> {
            generation++
            return List(n) { nextId++.also { rows += R(it, addedSec, generation, pending) } }
        }

        fun publish(id: Long) {
            generation++
            rows.first { it.id == id }.apply {
                pending = false
                modified = generation
            }
        }

        /** generationSelection + `IS_PENDING = 0`, in GENERATION_ORDER. */
        fun afterGeneration(c: ScanCursor.Generation): Iterator<ScanPaging.Row> = rows
            .filter { !it.pending && (it.modified > c.generation || (it.modified == c.generation && it.id > c.lastId)) }
            .sortedWith(compareBy({ it.modified }, { it.id }))
            .map { ScanPaging.Row(it.id, it.modified) }
            .iterator()

        /** `DATE_ADDED > doneSec AND IS_PENDING = 0`, by (DATE_ADDED, _ID). */
        fun afterAdded(c: ScanCursor.Added): Iterator<ScanPaging.Row> = rows
            .filter { !it.pending && it.addedSec > c.doneSec }
            .sortedWith(compareBy({ it.addedSec }, { it.id }))
            .map { ScanPaging.Row(it.id, it.addedSec) }
            .iterator()
    }

    /** Pages to the end like the core: the ids returned, in order, and the cursor after the last page. */
    private fun scanAll(v: Volume, from: ScanCursor.Generation, limit: Int): Pair<List<Long>, ScanCursor.Generation> {
        var cursor = from
        val ids = mutableListOf<Long>()
        repeat(10_000) {
            val page = ScanPaging.byGeneration(cursor, v.afterGeneration(cursor), limit, v.generation)
            ids += page.ids
            cursor = page.next
            if (!page.more) return ids to cursor
        }
        error("no end")
    }

    private fun scanAll(v: Volume, from: ScanCursor.Added, limit: Int, nowSec: Long): Pair<List<Long>, ScanCursor.Added> {
        var cursor = from
        val ids = mutableListOf<Long>()
        repeat(10_000) {
            val page = ScanPaging.byAdded(cursor, v.afterAdded(cursor), limit, nowSec)
            ids += page.ids
            cursor = page.next
            if (!page.more) return ids to cursor
        }
        error("no end")
    }

    @Test
    fun theSelectionMatchesTheCursor() {
        val (sql, args) = ScanPaging.generationSelection(ScanCursor.Generation("v", 270, 71))
        assertEquals("(generation_modified > ? OR (generation_modified = ? AND _id > ?))", sql)
        assertEquals(listOf("270", "270", "71"), args)
        assertEquals("generation_modified ASC, _id ASC", ScanPaging.GENERATION_ORDER)
        assertEquals(listOf("0", "0", "-1"), ScanPaging.generationSelection(ScanPaging.firstGeneration("v")).second)
    }

    @Test
    fun aPictureStillPendingDuringAScanIsFoundOncePublished() {
        val v = Volume()
        val early = v.insert()
        val shot = v.insert(pending = true) // the camera is still writing it
        val later = v.insert()
        val (first, cursor) = scanAll(v, ScanPaging.firstGeneration("v"), 50)
        assertEquals(listOf(early, later), first)
        assertTrue("the cursor passed the pending row", cursor.generation >= 2)

        v.publish(shot)
        val (second, _) = scanAll(v, cursor, 50)
        assertEquals(listOf(shot), second)
    }

    @Test
    fun aPageCutInsideOneGenerationGoesOnFromTheLastId() {
        val v = Volume()
        val batch = v.insertBatch(5) // one transaction, one generation
        val p1 = ScanPaging.byGeneration(ScanPaging.firstGeneration("v"), v.afterGeneration(ScanPaging.firstGeneration("v")), 2, v.generation)
        assertEquals(batch.take(2), p1.ids)
        assertTrue(p1.more)
        assertEquals(ScanCursor.Generation("v", 1, batch[1]), p1.next)
        val p2 = ScanPaging.byGeneration(p1.next, v.afterGeneration(p1.next), 2, v.generation)
        assertEquals(batch.subList(2, 4), p2.ids)
        val p3 = ScanPaging.byGeneration(p2.next, v.afterGeneration(p2.next), 2, v.generation)
        assertEquals(listOf(batch[4]), p3.ids)
        assertFalse(p3.more)
        assertEquals(ScanCursor.COMPLETE, p3.next.lastId)
    }

    @Test
    fun aPageWithNothingNewMovesToTheGenerationAtStart() {
        val previous = ScanCursor.Generation("v", 10, 3)
        val page = ScanPaging.byGeneration(previous, emptyList<ScanPaging.Row>().iterator(), 20, 42)
        assertTrue(page.ids.isEmpty())
        assertFalse(page.more)
        assertEquals(ScanCursor.Generation("v", 42, ScanCursor.COMPLETE), page.next)
    }

    @Test
    fun everyPictureComesBackOnceWhateverThePagesAndTheTiming() {
        val random = Random(20261226)
        repeat(200) {
            val v = Volume()
            var cursor = ScanPaging.firstGeneration("v")
            val returned = mutableListOf<Long>()
            val pending = mutableListOf<Long>()
            repeat(60) {
                when (random.nextInt(5)) {
                    0 -> pending += v.insert(pending = true)
                    1 -> if (pending.isNotEmpty()) v.publish(pending.removeAt(random.nextInt(pending.size)))
                    2 -> v.insertBatch(1 + random.nextInt(4))
                    else -> {
                        val page = ScanPaging.byGeneration(cursor, v.afterGeneration(cursor), 1 + random.nextInt(3), v.generation)
                        returned += page.ids
                        cursor = page.next
                    }
                }
            }
            pending.forEach { v.publish(it) }
            returned += scanAll(v, cursor, 2).first
            assertEquals("each row exactly once", returned.size, returned.toSet().size)
            assertEquals(v.rows.map { it.id }.toSet(), returned.toSet())
        }
    }

    @Test
    fun beforeApi30APicturePendingDuringAScanIsFoundOncePublished() {
        val v = Volume()
        val now = 1_735_000_000L
        val early = v.insert(addedSec = now - 30)
        val shot = v.insert(addedSec = now - 20, pending = true)
        val later = v.insert(addedSec = now - 10)
        val (first, cursor) = scanAll(v, ScanCursor.Added(0), 50, now)
        assertEquals(listOf(early, later), first)
        assertEquals(now - ScanPaging.SETTLE_SEC, cursor.doneSec)
        assertEquals(setOf(early, later), cursor.seen)

        v.publish(shot) // DATE_ADDED stays what it was
        val (second, next) = scanAll(v, cursor, 50, now + 40)
        assertEquals(listOf(shot), second)
        assertEquals(setOf(early, later, shot), next.seen)
    }

    @Test
    fun beforeApi30SettledPicturesLeaveTheCursor() {
        val v = Volume()
        val now = 1_735_000_000L
        val a = v.insert(addedSec = now)
        val (_, cursor) = scanAll(v, ScanCursor.Added(0), 50, now)
        assertEquals(setOf(a), cursor.seen)
        val (again, settled) = scanAll(v, cursor, 50, now + ScanPaging.SETTLE_SEC + 1)
        assertTrue(again.isEmpty())
        assertEquals(now + 1, settled.doneSec)
        assertTrue(settled.seen.isEmpty())
    }

    @Test
    fun beforeApi30APictureAddedInTheSameSecondIsNotLost() {
        val v = Volume()
        val now = 1_735_000_000L
        val a = v.insert(addedSec = now)
        val (first, cursor) = scanAll(v, ScanCursor.Added(0), 50, now)
        assertEquals(listOf(a), first)
        val b = v.insert(addedSec = now)
        assertEquals(listOf(b), scanAll(v, cursor, 50, now).first)
    }

    @Test
    fun beforeApi30ACutPageNeverSettlesPastWhatItLeft() {
        val v = Volume()
        val now = 1_735_000_000L
        val ids = (1..5).map { v.insert(addedSec = now - 10_000 + it) }
        val p1 = ScanPaging.byAdded(ScanCursor.Added(0), v.afterAdded(ScanCursor.Added(0)), 2, now)
        assertEquals(ids.take(2), p1.ids)
        assertTrue(p1.more)
        assertEquals(now - 10_000 + 2, p1.next.doneSec) // the first row left is at +3
        val (rest, end) = scanAll(v, p1.next, 2, now)
        assertEquals(ids.drop(2), rest)
        assertEquals(now - ScanPaging.SETTLE_SEC, end.doneSec)
        assertTrue(end.seen.isEmpty())
    }

    @Test
    fun beforeApi30TheSeenWindowIsCapped() {
        val v = Volume()
        val now = 1_735_000_000L
        repeat(ScanPaging.MAX_SEEN + 50) { v.insert(addedSec = now) }
        val (all, cursor) = scanAll(v, ScanCursor.Added(0), 1000, now)
        assertEquals(ScanPaging.MAX_SEEN + 50, all.size)
        assertEquals(ScanPaging.MAX_SEEN, cursor.seen.size)
        // The newest ids stay; the dropped ones are only seen twice, never lost.
        assertTrue(cursor.seen.containsAll(all.takeLast(ScanPaging.MAX_SEEN)))
    }

    @Test
    fun aPageNeedsAPositiveLimit() {
        assertThrows(IllegalArgumentException::class.java) {
            ScanPaging.byGeneration(ScanPaging.firstGeneration("v"), emptyList<ScanPaging.Row>().iterator(), 0, 0)
        }
        assertThrows(IllegalArgumentException::class.java) {
            ScanPaging.byAdded(ScanCursor.Added(0), emptyList<ScanPaging.Row>().iterator(), 0, 0)
        }
    }
}
