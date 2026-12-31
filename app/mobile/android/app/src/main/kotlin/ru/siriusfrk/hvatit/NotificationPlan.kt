package ru.siriusfrk.hvatit

import org.json.JSONArray
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.objects
import ru.siriusfrk.hvatit.BridgeJson.requireString

/** A local notification of BRIDGE.md (`Notification`). */
data class LocalNotification(
    val id: String,
    val atMs: Long,
    val title: String,
    val body: String,
    val category: String,
    val payload: String,
    val thread: String,
) {
    fun toJson(): JSONObject = JSONObject()
        .put("id", id)
        .put("at_ms", atMs)
        .put("title", title)
        .put("body", body)
        .put("category", category)
        .put("payload", payload)
        .put("thread", thread)

    /** The channel (Android settings: «Напоминания», «Черновики», «Итоги дня»). */
    val channel: String
        get() = when (category) {
            "drafts" -> NotificationPlan.CHANNEL_DRAFTS
            "summary" -> NotificationPlan.CHANNEL_SUMMARY
            else -> NotificationPlan.CHANNEL_REMINDERS // reminder, water, weight
        }

    companion object {
        val CATEGORIES = setOf("reminder", "drafts", "summary", "water", "weight")

        fun fromJson(o: JSONObject): LocalNotification {
            val category = o.optString("category", "reminder")
            if (category !in CATEGORIES) throw BridgeError.invalidArgs(L10n.tr("Неизвестная категория уведомления: $category", "Unknown notification category: $category"))
            val id = o.requireString("id")
            if (id.isBlank()) throw BridgeError.invalidArgs(L10n.tr("Пустой id уведомления", "Empty notification id"))
            return LocalNotification(
                id = id,
                atMs = o.optLong("at_ms", 0L),
                title = o.optString("title", ""),
                body = o.optString("body", ""),
                category = category,
                payload = o.optString("payload", ""),
                thread = o.optString("thread", ""),
            )
        }
    }
}

/** Which of a `notify.schedule` list get an alarm (pure: JVM-tested). */
object NotificationPlan {
    const val CHANNEL_REMINDERS = "reminders"
    const val CHANNEL_DRAFTS = "drafts"
    const val CHANNEL_SUMMARY = "summary"

    /** Like iOS (the system keeps 64): the soonest ones; the Rust planner re-plans long before the last fires. */
    const val MAX_ITEMS = 60

    /** A reminder at most this late still fires (now); older ones are dropped. */
    const val LATE_GRACE_MS = 10 * 60 * 1000L

    fun parse(items: JSONArray): List<LocalNotification> = items.objects().map { LocalNotification.fromJson(it) }

    /** Future (or just missed) items, soonest first, one per id (the last one wins), at most [MAX_ITEMS]. */
    fun select(items: List<LocalNotification>, nowMs: Long): List<LocalNotification> =
        items.associateBy { it.id }.values
            .filter { it.atMs >= nowMs - LATE_GRACE_MS }
            .sortedWith(compareBy({ it.atMs }, { it.id }))
            .take(MAX_ITEMS)

    fun toJson(items: List<LocalNotification>): JSONArray = JSONArray().also { a -> items.forEach { a.put(it.toJson()) } }
}
