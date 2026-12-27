package ru.siriusfrk.hvatit

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Test

class NotificationPlanTest {
    private fun item(id: String, at: Long, category: String = "reminder") =
        LocalNotification(id, at, "t", "b", category, "hvatit://today", "")

    @Test
    fun keepsFutureAndJustMissedItemsSoonestFirst() {
        val now = 1_000_000_000L
        val items = listOf(
            item("late", now - NotificationPlan.LATE_GRACE_MS - 1),
            item("b", now + 2_000),
            item("grace", now - 60_000),
            item("a", now + 1_000),
        )
        assertEquals(listOf("grace", "a", "b"), NotificationPlan.select(items, now).map { it.id })
    }

    @Test
    fun oneItemPerIdTheLastWins() {
        val now = 0L
        val picked = NotificationPlan.select(listOf(item("x", 10), item("x", 20)), now)
        assertEquals(1, picked.size)
        assertEquals(20L, picked[0].atMs)
    }

    @Test
    fun capsTheList() {
        val items = (1..100).map { item("n$it", it * 1000L) }
        assertEquals(NotificationPlan.MAX_ITEMS, NotificationPlan.select(items, 0).size)
    }

    @Test
    fun channelsFollowCategories() {
        assertEquals("drafts", item("d", 1, "drafts").channel)
        assertEquals("summary", item("s", 1, "summary").channel)
        for (c in listOf("reminder", "water", "weight")) assertEquals("reminders", item("r", 1, c).channel)
    }

    @Test
    fun jsonRoundTrip() {
        val json = JSONArray().put(
            JSONObject().put("id", "meal-20261226-1330").put("at_ms", 5L).put("title", "Обед?")
                .put("body", "Пора бы").put("category", "drafts").put("payload", "hvatit://inbox").put("thread", "reminders"),
        )
        val parsed = NotificationPlan.parse(json)
        assertEquals("Обед?", parsed[0].title)
        assertEquals(parsed, NotificationPlan.parse(NotificationPlan.toJson(parsed)))
    }

    @Test
    fun rejectsUnknownCategoriesAndMissingIds() {
        assertThrows(BridgeError::class.java) {
            LocalNotification.fromJson(JSONObject().put("id", "a").put("category", "spam"))
        }
        assertThrows(BridgeError::class.java) { LocalNotification.fromJson(JSONObject().put("category", "reminder")) }
    }
}
