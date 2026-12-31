package ru.siriusfrk.hvatit

/**
 * BRIDGE.md `health.request` scopes ↔ Health Connect permissions (the strings `HealthPermission.getReadPermission`
 * and `getWritePermission` return; every one is declared in AndroidManifest.xml, the system silently drops the
 * rest). Pure: JVM-tested.
 */
object HealthScopes {
    private const val P = "android.permission.health."

    const val WRITE_NUTRITION = P + "WRITE_NUTRITION"
    const val WRITE_HYDRATION = P + "WRITE_HYDRATION"
    const val READ_WEIGHT = P + "READ_WEIGHT"
    const val READ_EXERCISE = P + "READ_EXERCISE"
    const val READ_STEPS = P + "READ_STEPS"
    const val READ_ACTIVE_CALORIES = P + "READ_ACTIVE_CALORIES_BURNED"
    const val READ_DISTANCE = P + "READ_DISTANCE"

    /**
     * Reads while no Activity of the app is on screen (workers, the media job). Without it Health Connect refuses
     * every read in the background; requested with the read scopes where Health Connect offers it.
     */
    const val READ_IN_BACKGROUND = P + "READ_HEALTH_DATA_IN_BACKGROUND"

    /** Scope → permissions; the first one decides whether the scope counts as granted. */
    private val WRITE = mapOf(
        "nutrition" to listOf(WRITE_NUTRITION),
        "water" to listOf(WRITE_HYDRATION),
    )
    private val READ = mapOf(
        "weight" to listOf(READ_WEIGHT),
        // A workout's active energy and distance are read over the session's time range.
        "workouts" to listOf(READ_EXERCISE, READ_ACTIVE_CALORIES, READ_DISTANCE),
        "steps" to listOf(READ_STEPS),
        "active_energy" to listOf(READ_ACTIVE_CALORIES),
    )

    /** [background]: Health Connect offers background reads, so they are asked for along with any read scope. */
    fun permissions(write: List<String>, read: List<String>, background: Boolean = false): Set<String> {
        val unknown = write.filterNot { it in WRITE } + read.filterNot { it in READ }
        if (unknown.isNotEmpty()) throw BridgeError.invalidArgs(L10n.tr("Неизвестные разделы Здоровья: ${unknown.joinToString()}", "Unknown Health sections: ${unknown.joinToString()}"))
        val extra = if (background && read.isNotEmpty()) listOf(READ_IN_BACKGROUND) else emptyList()
        return (write.flatMap { WRITE.getValue(it) } + read.flatMap { READ.getValue(it) } + extra).toSet()
    }

    /**
     * The person allowed a read that needs [needed]: every one of them is granted. Such a read refused with a
     * SecurityException all the same is Health Connect's rule that only an app on screen reads (unless it holds
     * [READ_IN_BACKGROUND]), not a refusal.
     */
    fun allowsRead(needed: Collection<String>, granted: Set<String>): Boolean =
        needed.isNotEmpty() && needed.all { it in granted }

    fun grantedWrite(requested: List<String>, granted: Set<String>): List<String> =
        requested.filter { s -> WRITE[s]?.first()?.let { it in granted } == true }

    fun grantedRead(requested: List<String>, granted: Set<String>): List<String> =
        requested.filter { s -> READ[s]?.first()?.let { it in granted } == true }

    /** `NutritionRecord.MEAL_TYPE_*` (androidx MealType): unknown 0, breakfast 1, lunch 2, dinner 3, snack 4. */
    fun mealType(name: String): Int = when (name) {
        "breakfast" -> 1
        "lunch" -> 2
        "dinner" -> 3
        "snack" -> 4
        else -> 0
    }
}
