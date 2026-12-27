package ru.siriusfrk.hvatit

import java.util.Base64

/**
 * The opaque cursor of `photos.scan` (Rust stores it as is). Camera apps insert a picture as pending
 * (`IS_PENDING = 1`, invisible to other apps) and publish it seconds later; a cursor must never pass a picture
 * that was still pending when it moved.
 *
 * - [Generation] (API 30+): MediaStore's `GENERATION_MODIFIED`, with `_ID` as the tie breaker within one
 *   generation. Publishing a pending picture moves its GENERATION_MODIFIED past any cursor of that time
 *   (GENERATION_ADDED would stay behind). Generations only grow, whatever the clocks do, but restart when the
 *   volume's database is rebuilt, which [version] (`MediaStore.getVersion`) detects. [lastId] = [COMPLETE]: every
 *   row up to [generation] was seen.
 * - [Added] (API 26–29): `DATE_ADDED` keeps the time a picture was inserted, pending or not, so a cursor only
 *   settles [ScanPaging.SETTLE_SEC] behind the clock: [doneSec] is the settled part, [seen] the ids already
 *   returned after it.
 *
 * Earlier formats decode to a cursor that returns at least everything they had not returned yet; a picture seen
 * twice is harmless (the core keeps the ids it queued).
 */
sealed class ScanCursor {
    abstract fun encode(): String

    data class Generation(val version: String, val generation: Long, val lastId: Long = COMPLETE) : ScanCursor() {
        override fun encode(): String =
            "g2:" + Base64.getUrlEncoder().withoutPadding().encodeToString(version.toByteArray(Charsets.UTF_8)) +
                ":$generation:$lastId"
    }

    data class Added(val doneSec: Long, val seen: Set<Long> = emptySet()) : ScanCursor() {
        override fun encode(): String = "d2:$doneSec:" + seen.sorted().joinToString(",")
    }

    companion object {
        const val COMPLETE = Long.MAX_VALUE

        /** null for an empty, foreign or damaged cursor: the scan then starts from `since_ms`. */
        fun decode(s: String?): ScanCursor? {
            if (s.isNullOrBlank()) return null
            val parts = s.split(':')
            return try {
                when {
                    parts[0] == "g2" && parts.size == 4 ->
                        Generation(version(parts[1]), nonNegative(parts[2]), nonNegative(parts[3]))
                    // GENERATION_ADDED of the first version: every row modified after it is a superset.
                    parts[0] == "g1" && parts.size == 3 -> Generation(version(parts[1]), nonNegative(parts[2]))
                    parts[0] == "d2" && parts.size == 3 -> Added(
                        nonNegative(parts[1]),
                        if (parts[2].isEmpty()) emptySet() else parts[2].split(',').map { nonNegative(it) }.toSet(),
                    )
                    // (DATE_ADDED, _ID) of the first version: its last second is read again.
                    parts[0] == "d1" && parts.size == 3 -> {
                        nonNegative(parts[2])
                        Added((nonNegative(parts[1]) - 1).coerceAtLeast(0))
                    }
                    else -> null
                }
            } catch (e: IllegalArgumentException) {
                null
            }
        }

        private fun version(b64: String): String = String(Base64.getUrlDecoder().decode(b64), Charsets.UTF_8)

        private fun nonNegative(s: String): Long = s.toLong().also { require(it >= 0) }
    }
}
