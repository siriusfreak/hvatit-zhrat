package ru.siriusfrk.hvatit

/**
 * Which MediaStore rows a `photos.scan` page returns and where its [ScanCursor] goes next, apart from MediaStore
 * itself (JVM-tested). The scanner (LibraryScanner, `auto` flavor) runs the query this file describes and hands the
 * rows over in the query's order.
 */
object ScanPaging {
    /** API 26–29: how long a picture may stay pending and still be found once it is published. */
    const val SETTLE_SEC = 20 * 60L

    /** At most this many ids of the unsettled window ride in a cursor; one dropped is only seen twice. */
    const val MAX_SEEN = 1000

    /** A row of the query: `_ID` and the order key (GENERATION_MODIFIED, or DATE_ADDED in seconds). */
    data class Row(val id: Long, val key: Long)

    class Page<C : ScanCursor>(val ids: List<Long>, val next: C, val more: Boolean)

    /** Before every row of a (re)built MediaStore volume. */
    fun firstGeneration(version: String) = ScanCursor.Generation(version, 0, -1)

    /**
     * API 30+: the rows after [previous] in (GENERATION_MODIFIED, `_ID`) order, as SQL for MediaStore (the column
     * names are MediaStore's; `?` arguments in order).
     */
    fun generationSelection(previous: ScanCursor.Generation): Pair<String, List<String>> {
        val gen = "generation_modified"
        val g = previous.generation.toString()
        return "($gen > ? OR ($gen = ? AND _id > ?))" to listOf(g, g, previous.lastId.toString())
    }

    const val GENERATION_ORDER = "generation_modified ASC, _id ASC"

    /**
     * API 30+. [rows]: what [generationSelection] (plus the scanner's own filters) returned, in [GENERATION_ORDER].
     * [generationAtStart] is `MediaStore.getGeneration` read before the query: a page that reaches the end moves
     * the cursor at least there, since a later change (a pending picture published included) gets a higher one.
     */
    fun byGeneration(
        previous: ScanCursor.Generation,
        rows: Iterator<Row>,
        limit: Int,
        generationAtStart: Long,
    ): Page<ScanCursor.Generation> {
        require(limit > 0) { "limit must be positive" }
        val ids = mutableListOf<Long>()
        var last: Row? = null
        while (rows.hasNext()) {
            val r = rows.next()
            if (ids.size == limit) {
                val end = last ?: error("unreachable: limit > 0")
                return Page(ids, previous.copy(generation = end.key, lastId = end.id), more = true)
            }
            ids += r.id
            last = r
        }
        val reached = maxOf(previous.generation, last?.key ?: 0, generationAtStart)
        return Page(ids, previous.copy(generation = reached, lastId = ScanCursor.COMPLETE), more = false)
    }

    /**
     * API 26–29. [rows]: `DATE_ADDED > previous.doneSec` (plus the scanner's filters), ascending by
     * (DATE_ADDED, `_ID`). Ids in `previous.seen` were returned before and are skipped. The settled part only
     * reaches [nowSec] − [SETTLE_SEC]: a picture inserted pending within that window is invisible now and may
     * appear later with its old DATE_ADDED, and a picture added in the same second as the last one is not lost.
     */
    fun byAdded(previous: ScanCursor.Added, rows: Iterator<Row>, limit: Int, nowSec: Long): Page<ScanCursor.Added> {
        require(limit > 0) { "limit must be positive" }
        val ids = mutableListOf<Long>()
        // id → DATE_ADDED of every row met after doneSec, returned before or now.
        val met = mutableMapOf<Long, Long>()
        var firstLeft: Long? = null
        while (rows.hasNext()) {
            val r = rows.next()
            if (r.id in previous.seen) {
                met[r.id] = r.key
                continue
            }
            if (ids.size == limit) {
                firstLeft = r.key
                break
            }
            ids += r.id
            met[r.id] = r.key
        }
        val settled = nowSec - SETTLE_SEC
        val done = maxOf(previous.doneSec, firstLeft?.let { minOf(it - 1, settled) } ?: settled)
        // What stays after `done`: the rows met (their DATE_ADDED is known), and on a page cut short the earlier
        // ids not met this time (they lie after the cut, so after `done`). Ids gone from MediaStore drop out.
        val kept = met.filterValues { it > done }.keys + (if (firstLeft != null) previous.seen - met.keys else emptySet())
        val seen = if (kept.size > MAX_SEEN) kept.sortedDescending().take(MAX_SEEN).toSet() else kept
        return Page(ids, ScanCursor.Added(done, seen), more = firstLeft != null)
    }
}
