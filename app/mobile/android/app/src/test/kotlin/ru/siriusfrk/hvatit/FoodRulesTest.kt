package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class FoodRulesTest {
    @Test
    fun dishAboveThresholdIsFood() {
        val v = FoodRules.classify(listOf("Pizza" to 0.82f, "Table" to 0.7f))
        assertEquals("food", v.kind)
        assertEquals(0.82f, v.score, 1e-6f)
    }

    @Test
    fun dishBelowThresholdIsOther() {
        assertEquals("other", FoodRules.classify(listOf("Food" to 0.55f)).kind)
    }

    @Test
    fun tablewareNeedsMoreConfidence() {
        assertEquals("other", FoodRules.classify(listOf("Tableware" to 0.7f)).kind)
        assertEquals("food", FoodRules.classify(listOf("Tableware" to 0.8f)).kind)
        assertEquals("food", FoodRules.classify(listOf("Cutlery" to 0.76f, "Sky" to 0.9f)).kind)
    }

    @Test
    fun drinksHaveTheirOwnThreshold() {
        assertEquals("other", FoodRules.classify(listOf("Coffee" to 0.65f)).kind)
        assertEquals("food", FoodRules.classify(listOf("Cappuccino" to 0.71f)).kind)
    }

    @Test
    fun scoreIsTheBestMatchingLabelNotTheTopLabel() {
        val v = FoodRules.classify(listOf("Sky" to 0.95f, "Meal" to 0.64f, "Fast food" to 0.7f))
        assertEquals("food", v.kind)
        assertEquals(0.7f, v.score, 1e-6f)
    }

    @Test
    fun otherReportsTheTopConfidenceAndLabelsAreCappedAndSorted() {
        val labels = (1..12).map { "label$it" to it / 20f }
        val v = FoodRules.classify(labels)
        assertEquals("other", v.kind)
        assertEquals(0.6f, v.score, 1e-6f)
        assertEquals(FoodRules.MAX_LABELS, v.labels.size)
        assertEquals("label12", v.labels.first().first)
        assertTrue(v.labels.zipWithNext().all { (a, b) -> a.second >= b.second })
    }

    @Test
    fun caseAndSpacesDoNotMatter() {
        assertEquals("food", FoodRules.classify(listOf("  FAST FOOD " to 0.61f)).kind)
        assertEquals("fast food", FoodRules.classify(listOf("  FAST FOOD " to 0.61f)).labels.first().first)
    }

    @Test
    fun aFlowerIsNotAMeal() {
        // Labels of real photos: a sunflower, a borscht with herbs, a fruit salad among leaves.
        assertEquals("other", FoodRules.classify(listOf("Petal" to 0.99f, "Flower" to 0.98f, "Plant" to 0.86f, "Cuisine" to 0.84f)).kind)
        assertEquals("food", FoodRules.classify(listOf("Food" to 0.96f, "Cuisine" to 0.9f, "Flower" to 0.65f, "Plant" to 0.49f)).kind)
        assertEquals("food", FoodRules.classify(listOf("Plant" to 0.7f, "Food" to 0.63f)).kind)
    }

    @Test
    fun emptyIsOtherWithZeroScore() {
        val v = FoodRules.classify(emptyList())
        assertEquals("other", v.kind)
        assertEquals(0f, v.score, 0f)
        assertTrue(v.labels.isEmpty())
    }
}
