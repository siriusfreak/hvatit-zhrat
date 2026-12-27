package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test

class HealthScopesTest {
    @Test
    fun scopesMapToDeclaredPermissions() {
        val p = HealthScopes.permissions(listOf("nutrition", "water"), listOf("weight", "workouts", "steps", "active_energy"))
        assertEquals(
            setOf(
                HealthScopes.WRITE_NUTRITION, HealthScopes.WRITE_HYDRATION, HealthScopes.READ_WEIGHT,
                HealthScopes.READ_EXERCISE, HealthScopes.READ_ACTIVE_CALORIES, HealthScopes.READ_DISTANCE,
                HealthScopes.READ_STEPS,
            ),
            p,
        )
        assertTrue(p.all { it.startsWith("android.permission.health.") })
    }

    @Test
    fun backgroundReadsComeWithReadScopesOnly() {
        val read = HealthScopes.permissions(emptyList(), listOf("weight"), background = true)
        assertEquals(setOf(HealthScopes.READ_WEIGHT, HealthScopes.READ_IN_BACKGROUND), read)
        assertEquals("android.permission.health.READ_HEALTH_DATA_IN_BACKGROUND", HealthScopes.READ_IN_BACKGROUND)
        // Writes work in the background without it; without Health Connect's offer it is never asked for.
        assertEquals(setOf(HealthScopes.WRITE_NUTRITION), HealthScopes.permissions(listOf("nutrition"), emptyList(), background = true))
        assertEquals(setOf(HealthScopes.READ_WEIGHT), HealthScopes.permissions(emptyList(), listOf("weight"), background = false))
    }

    @Test
    fun aRefusedReadIsTheBackgroundRuleOnlyWhenEverythingItNeedsIsGranted() {
        val granted = setOf(HealthScopes.READ_WEIGHT, HealthScopes.READ_STEPS)
        assertTrue(HealthScopes.allowsRead(listOf(HealthScopes.READ_WEIGHT), granted))
        assertTrue(HealthScopes.allowsRead(listOf(HealthScopes.READ_WEIGHT, HealthScopes.READ_STEPS), granted))
        assertFalse(HealthScopes.allowsRead(listOf(HealthScopes.READ_EXERCISE), granted))
        assertFalse(HealthScopes.allowsRead(listOf(HealthScopes.READ_STEPS, HealthScopes.READ_EXERCISE), granted))
        assertFalse(HealthScopes.allowsRead(emptyList(), granted))
    }

    @Test
    fun unknownScopesAreInvalid() {
        assertThrows(BridgeError::class.java) { HealthScopes.permissions(listOf("sleep"), emptyList()) }
    }

    @Test
    fun grantedScopesFollowTheirFirstPermission() {
        val granted = setOf(HealthScopes.WRITE_NUTRITION, HealthScopes.READ_EXERCISE, HealthScopes.READ_STEPS)
        assertEquals(listOf("nutrition"), HealthScopes.grantedWrite(listOf("nutrition", "water"), granted))
        assertEquals(listOf("workouts", "steps"), HealthScopes.grantedRead(listOf("weight", "workouts", "steps"), granted))
    }

    @Test
    fun mealTypes() {
        assertEquals(1, HealthScopes.mealType("breakfast"))
        assertEquals(2, HealthScopes.mealType("lunch"))
        assertEquals(3, HealthScopes.mealType("dinner"))
        assertEquals(4, HealthScopes.mealType("snack"))
        assertEquals(0, HealthScopes.mealType("unknown"))
        assertEquals(0, HealthScopes.mealType("brunch"))
    }

    @Test
    fun exerciseNames() {
        assertEquals("running", HealthBridge.exerciseName(androidx.health.connect.client.records.ExerciseSessionRecord.EXERCISE_TYPE_RUNNING))
        assertEquals("other", HealthBridge.exerciseName(-1))
    }
}
