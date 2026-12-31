package ru.siriusfrk.hvatit

/**
 * What an on-device label set means for the diary (BRIDGE.md `photos.scan`, Android rules). The labels are ML Kit's
 * base image-labeling model (447 English labels); only `food` photos ever leave the phone. Receipts and scales are
 * not recognisable from these labels (v1: `other`).
 */
object FoodRules {
    /** Dishes and meals: food at ≥ [DISH_MIN]. */
    private val DISH = setOf(
        "food", "meal", "cuisine", "lunch", "supper", "breakfast", "dinner", "fast food", "eating",
        "bento", "cheeseburger", "hot dog", "couscous", "cookie", "pasteles", "gelato", "pho", "pizza", "sushi",
        "bread", "cake", "pie", "icing", "fruit", "vegetable",
    )

    /** Drinks with calories: at ≥ [DRINK_MIN] (a café photo is often "coffee" without a cup in sight). */
    private val DRINK = setOf("juice", "cola", "cappuccino", "coffee", "wine", "alcohol")

    /** The table setting alone: at ≥ [TABLEWARE_MIN]. */
    private val TABLEWARE = setOf("tableware", "cutlery", "cup", "saucer")

    /**
     * Flowers and greenery: food does not count when one of these is surer than it by [GREENERY_LEAD] (real photos: a
     * sunflower gave "cuisine" 0.84 next to "petal" 0.99; on plates "flower" and "plant" stay well below "food").
     */
    private val GREENERY = setOf("petal", "flower", "plant", "garden", "forest", "branch", "field", "prairie")
    const val GREENERY_LEAD = 0.1f

    const val DISH_MIN = 0.6f
    const val DRINK_MIN = 0.7f
    const val TABLEWARE_MIN = 0.75f

    /** The labels reported with an asset (`labels`, ≤ 8, best first). */
    const val MAX_LABELS = 8

    class Verdict(val kind: String, val score: Float, val labels: List<Pair<String, Float>>)

    /** [labels]: (text, confidence) as ML Kit returns them, any order and case. */
    fun classify(labels: List<Pair<String, Float>>): Verdict {
        val sorted = labels.sortedByDescending { it.second }
        var food = 0f
        for ((text, confidence) in sorted) {
            val t = text.trim().lowercase()
            val min = when (t) {
                in DISH -> DISH_MIN
                in DRINK -> DRINK_MIN
                in TABLEWARE -> TABLEWARE_MIN
                else -> continue
            }
            if (confidence >= min && confidence > food) food = confidence
        }
        val greenery = sorted.firstOrNull { it.first.trim().lowercase() in GREENERY }?.second ?: 0f
        if (greenery >= food + GREENERY_LEAD) food = 0f
        val top = sorted.take(MAX_LABELS).map { (text, c) -> text.trim().lowercase() to c }
        return if (food > 0f) {
            Verdict("food", food, top)
        } else {
            // The confidence of "other": how sure the model was of what it did see.
            Verdict("other", sorted.firstOrNull()?.second ?: 0f, top)
        }
    }
}
