package ru.siriusfrk.hvatit

import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.edit
import androidx.core.net.toUri
import androidx.health.connect.client.HealthConnectClient
import androidx.health.connect.client.HealthConnectFeatures
import androidx.health.connect.client.PermissionController
import androidx.health.connect.client.aggregate.AggregateMetric
import androidx.health.connect.client.records.ActiveCaloriesBurnedRecord
import androidx.health.connect.client.records.DistanceRecord
import androidx.health.connect.client.records.ExerciseSessionRecord
import androidx.health.connect.client.records.HydrationRecord
import androidx.health.connect.client.records.NutritionRecord
import androidx.health.connect.client.records.Record
import androidx.health.connect.client.records.StepsRecord
import androidx.health.connect.client.records.WeightRecord
import androidx.health.connect.client.records.metadata.DataOrigin
import androidx.health.connect.client.records.metadata.Metadata
import androidx.health.connect.client.request.AggregateGroupByPeriodRequest
import androidx.health.connect.client.request.AggregateRequest
import androidx.health.connect.client.request.ReadRecordsRequest
import androidx.health.connect.client.time.TimeRangeFilter
import androidx.health.connect.client.units.Energy
import androidx.health.connect.client.units.Mass
import androidx.health.connect.client.units.Volume
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.objects
import ru.siriusfrk.hvatit.BridgeJson.strings
import ru.siriusfrk.hvatit.BridgeJson.toJsonArray
import java.time.Instant
import java.time.LocalDate
import java.time.Period
import java.time.ZoneId
import kotlin.reflect.KClass

/**
 * `health.*` over Health Connect (Android 14+: part of the system; Android 9–13: the Play app). Meals are
 * `NutritionRecord`s and water `HydrationRecord`s keyed by the diary's sync id (`clientRecordId`) and versioned by
 * its `change_seq` (`clientRecordVersion`): Health Connect keeps the highest version, so re-sending is harmless.
 * Reads skip what this app wrote. Every call needs its permission (SecurityException → `denied`).
 *
 * Health Connect answers reads only while an Activity of the app is on screen, unless the app holds
 * READ_HEALTH_DATA_IN_BACKGROUND (asked for with the read scopes where Health Connect offers it). A read refused
 * by that rule is `unavailable`, never `denied`: hz-core records `denied` as the person's refusal and stops
 * reading that scope, while `unavailable` is retried by the next run, the foreground one included ([reading]).
 */
object HealthBridge {
    private const val PREFS = "hvatit_health"
    private const val KEY_REQUESTED = "requested"
    private const val HC_PACKAGE = "com.google.android.apps.healthdata"

    private val READ_IN_FOREGROUND_ONLY: String
        get() = L10n.tr(
            "Health Connect отдаёт данные только открытому приложению: заберу их, когда заглянете",
            "Health Connect only gives data to an open app: I'll pick it up next time you open it",
        )

    /** Health Connect accepts at most 1000 records per insert. */
    private const val CHUNK = 500
    private const val MAX_NAME = 300
    private const val MAX_SAMPLES = 2000
    private const val MAX_WORKOUTS = 200

    private fun sdkStatus(context: Context): Int = HealthConnectClient.getSdkStatus(context)

    private fun client(context: Context): HealthConnectClient = when (sdkStatus(context)) {
        HealthConnectClient.SDK_AVAILABLE -> HealthConnectClient.getOrCreate(context)
        HealthConnectClient.SDK_UNAVAILABLE_PROVIDER_UPDATE_REQUIRED ->
            throw BridgeError.unavailable(L10n.tr("Установите или обновите Health Connect", "Install or update Health Connect"))
        else -> throw BridgeError.unavailable(L10n.tr("Health Connect недоступен на этом телефоне", "Health Connect isn't available on this phone"))
    }

    suspend fun status(context: Context): JSONObject {
        val sdk = sdkStatus(context)
        val available = sdk == HealthConnectClient.SDK_AVAILABLE
        val asked = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY_REQUESTED, false)
        val anyGranted = available && try {
            HealthConnectClient.getOrCreate(context).permissionController.getGrantedPermissions().isNotEmpty()
        } catch (e: Exception) {
            false
        }
        return JSONObject()
            .put("available", available)
            .put("needs_install", sdk == HealthConnectClient.SDK_UNAVAILABLE_PROVIDER_UPDATE_REQUIRED)
            .put("requested", asked || anyGranted)
    }

    suspend fun request(context: Context, a: JSONObject): JSONObject {
        val write = a.optJSONArray("write")?.strings() ?: emptyList()
        val read = a.optJSONArray("read")?.strings() ?: emptyList()
        HealthScopes.permissions(write, read) // unknown scopes are invalid_args before anything is shown
        val client = client(context)
        // A worker or the media job reads with no Activity on screen: that needs one more permission.
        val wanted = HealthScopes.permissions(write, read, background = offersBackgroundReads(client))
        if (!client.permissionController.getGrantedPermissions().containsAll(wanted)) {
            val contract = PermissionController.createRequestPermissionResultContract()
            // Android 14+: health permissions are platform runtime permissions and the contract is androidx's
            // RequestMultiplePermissions, whose Intent only a ComponentActivity's registry understands: ask through
            // requestPermissions. Android 9–13: the contract's Intent opens the Health Connect app.
            if (contract.createIntent(context, wanted).action ==
                ActivityResultContracts.RequestMultiplePermissions.ACTION_REQUEST_PERMISSIONS
            ) {
                ProxyActivity.requestPermissions(context, wanted.toTypedArray())
            } else {
                ProxyActivity.startForResult { ctx -> contract.createIntent(ctx, wanted) }
            }
        }
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit { putBoolean(KEY_REQUESTED, true) }
        // The contract's answer is the set granted in that dialog; the full state is what counts.
        val granted = client.permissionController.getGrantedPermissions()
        return JSONObject()
            .put("granted_write", HealthScopes.grantedWrite(write, granted).toJsonArray())
            .put("granted_read", HealthScopes.grantedRead(read, granted).toJsonArray())
    }

    suspend fun writeMeals(context: Context, a: JSONObject): JSONObject {
        val records = a.getJSONArray("meals").objects().map { nutrition(it) }
        val client = client(context)
        records.chunked(CHUNK).forEach { client.insertRecords(it) }
        return JSONObject().put("written", records.size)
    }

    suspend fun deleteMeals(context: Context, a: JSONObject): JSONObject =
        delete(context, NutritionRecord::class, a.getJSONArray("sync_ids").strings())

    suspend fun writeWater(context: Context, a: JSONObject): JSONObject {
        val records = a.getJSONArray("items").objects().map { hydration(it) }
        val client = client(context)
        records.chunked(CHUNK).forEach { client.insertRecords(it) }
        return JSONObject().put("written", records.size)
    }

    suspend fun deleteWater(context: Context, a: JSONObject): JSONObject =
        delete(context, HydrationRecord::class, a.getJSONArray("sync_ids").strings())

    private suspend fun delete(context: Context, type: KClass<out Record>, ids: List<String>): JSONObject {
        val client = client(context)
        ids.chunked(CHUNK).forEach {
            client.deleteRecords(type, recordIdsList = emptyList(), clientRecordIdsList = it)
        }
        return JSONObject().put("deleted", ids.size)
    }

    suspend fun readWeights(context: Context, a: JSONObject): JSONObject {
        val client = client(context)
        val since = Instant.ofEpochMilli(a.optLong("since_ms", 0L).coerceAtLeast(0L))
        val own = context.packageName
        val granted = client.permissionController.getGrantedPermissions()
        return reading(granted, listOf(HealthScopes.READ_WEIGHT)) {
            val samples = JSONArray()
            var token: String? = null
            do {
                val page = client.readRecords(
                    ReadRecordsRequest(WeightRecord::class, TimeRangeFilter.after(since), pageToken = token),
                )
                for (r in page.records) {
                    if (r.metadata.dataOrigin.packageName == own) continue
                    samples.put(
                        JSONObject()
                            .put("id", r.metadata.id)
                            .put("at_ms", r.time.toEpochMilli())
                            .put("kg", r.weight.inKilograms),
                    )
                }
                token = page.pageToken
            } while (!token.isNullOrEmpty() && samples.length() < MAX_SAMPLES)
            JSONObject().put("samples", samples)
        }
    }

    suspend fun readWorkouts(context: Context, a: JSONObject): JSONObject {
        val client = client(context)
        val since = Instant.ofEpochMilli(a.optLong("since_ms", 0L).coerceAtLeast(0L))
        val own = context.packageName
        val granted = client.permissionController.getGrantedPermissions()
        return reading(granted, listOf(HealthScopes.READ_EXERCISE)) { workouts(client, since, own, granted) }
    }

    private suspend fun workouts(client: HealthConnectClient, since: Instant, own: String, granted: Set<String>): JSONObject {
        val metrics = buildSet<AggregateMetric<*>> {
            if (HealthScopes.READ_ACTIVE_CALORIES in granted) add(ActiveCaloriesBurnedRecord.ACTIVE_CALORIES_TOTAL)
            if (HealthScopes.READ_DISTANCE in granted) add(DistanceRecord.DISTANCE_TOTAL)
        }
        val sessions = mutableListOf<ExerciseSessionRecord>()
        var token: String? = null
        do {
            val page = client.readRecords(
                ReadRecordsRequest(ExerciseSessionRecord::class, TimeRangeFilter.after(since), pageToken = token),
            )
            sessions += page.records.filter { it.metadata.dataOrigin.packageName != own }
            token = page.pageToken
        } while (!token.isNullOrEmpty() && sessions.size < MAX_WORKOUTS)
        val out = JSONArray()
        for (s in sessions.take(MAX_WORKOUTS)) {
            var kcal = 0.0
            var km = 0.0
            if (metrics.isNotEmpty() && s.endTime.isAfter(s.startTime)) {
                val agg = client.aggregate(AggregateRequest(metrics, TimeRangeFilter.between(s.startTime, s.endTime)))
                kcal = agg[ActiveCaloriesBurnedRecord.ACTIVE_CALORIES_TOTAL]?.inKilocalories ?: 0.0
                km = agg[DistanceRecord.DISTANCE_TOTAL]?.inKilometers ?: 0.0
            }
            out.put(
                JSONObject()
                    .put("id", s.metadata.id)
                    .put("start_ms", s.startTime.toEpochMilli())
                    .put("end_ms", s.endTime.toEpochMilli())
                    .put("type", exerciseName(s.exerciseType))
                    .put("title", s.title ?: "")
                    .put("active_kcal", kcal)
                    .put("distance_km", km),
            )
        }
        return JSONObject().put("workouts", out)
    }

    /**
     * Debug builds (the self-test's `health_meals` mode): the `NutritionRecord`s this app wrote since `since_ms`, as
     * Health Connect keeps them. Health Connect lets an app read its own records of a type it may write, so no read
     * permission for nutrition is asked for.
     */
    suspend fun readOwnMeals(context: Context, a: JSONObject): JSONObject {
        val client = client(context)
        val since = Instant.ofEpochMilli(a.optLong("since_ms", 0L).coerceAtLeast(0L))
        val own = setOf(DataOrigin(context.packageName))
        val meals = JSONArray()
        var token: String? = null
        do {
            val page = client.readRecords(
                ReadRecordsRequest(NutritionRecord::class, TimeRangeFilter.after(since), own, pageToken = token),
            )
            for (r in page.records) {
                meals.put(
                    JSONObject()
                        .put("sync_id", r.metadata.clientRecordId ?: "")
                        .put("version", r.metadata.clientRecordVersion)
                        .put("at_ms", r.startTime.toEpochMilli())
                        .put("name", r.name ?: "")
                        .put("meal_type", r.mealType)
                        .put("kcal", r.energy?.inKilocalories ?: JSONObject.NULL)
                        .put("protein_g", r.protein?.inGrams ?: JSONObject.NULL)
                        .put("fat_g", r.totalFat?.inGrams ?: JSONObject.NULL)
                        .put("carbs_g", r.totalCarbohydrate?.inGrams ?: JSONObject.NULL)
                        .put("fiber_g", r.dietaryFiber?.inGrams ?: JSONObject.NULL),
                )
            }
            token = page.pageToken
        } while (!token.isNullOrEmpty() && meals.length() < MAX_SAMPLES)
        return JSONObject().put("meals", meals)
    }

    /** Steps and active energy per local day, oldest first, today last; days without data are zeros. */
    suspend fun readDaily(context: Context, a: JSONObject): JSONObject {
        val client = client(context)
        val days = a.optInt("days", 7).coerceIn(1, 90)
        val granted = client.permissionController.getGrantedPermissions()
        val needed = listOf(HealthScopes.READ_STEPS, HealthScopes.READ_ACTIVE_CALORIES).filter { it in granted }
        if (needed.isEmpty()) throw BridgeError.denied(L10n.tr("Нет доступа к шагам и активности в Health Connect", "No access to steps and activity in Health Connect"))
        return reading(granted, needed) { daily(client, days, granted) }
    }

    private suspend fun daily(client: HealthConnectClient, days: Int, granted: Set<String>): JSONObject {
        val metrics = buildSet<AggregateMetric<*>> {
            if (HealthScopes.READ_STEPS in granted) add(StepsRecord.COUNT_TOTAL)
            if (HealthScopes.READ_ACTIVE_CALORIES in granted) add(ActiveCaloriesBurnedRecord.ACTIVE_CALORIES_TOTAL)
        }
        val zone = ZoneId.systemDefault()
        val today = LocalDate.now(zone)
        val first = today.minusDays((days - 1).toLong())
        val groups = client.aggregateGroupByPeriod(
            AggregateGroupByPeriodRequest(
                metrics = metrics,
                timeRangeFilter = TimeRangeFilter.between(first.atStartOfDay(), today.plusDays(1).atStartOfDay()),
                timeRangeSlicer = Period.ofDays(1),
            ),
        )
        val byDay = groups.associateBy { it.startTime.toLocalDate() }
        val out = JSONArray()
        var day = first
        while (!day.isAfter(today)) {
            val g = byDay[day]?.result
            out.put(
                JSONObject()
                    .put("date", day.toString())
                    .put("steps", g?.get(StepsRecord.COUNT_TOTAL) ?: 0L)
                    .put("active_kcal", Math.round(g?.get(ActiveCaloriesBurnedRecord.ACTIVE_CALORIES_TOTAL)?.inKilocalories ?: 0.0)),
            )
            day = day.plusDays(1)
        }
        return JSONObject().put("days", out)
    }

    /**
     * A read that needs [needed] (all granted, or Health Connect refuses it as `denied`). With no Activity of the app
     * on screen and no background permission Health Connect would refuse it anyway: `unavailable` at once. A
     * SecurityException although [needed] is granted is the same rule (the app left the screen during the call).
     */
    private suspend fun <T> reading(granted: Set<String>, needed: List<String>, read: suspend () -> T): T {
        val allowed = HealthScopes.allowsRead(needed, granted)
        if (allowed && HealthScopes.READ_IN_BACKGROUND !in granted && Foreground.current() == null) {
            throw BridgeError.unavailable(READ_IN_FOREGROUND_ONLY)
        }
        return try {
            read()
        } catch (e: SecurityException) {
            if (allowed) throw BridgeError.unavailable(READ_IN_FOREGROUND_ONLY) else throw e
        }
    }

    /** Whether this Health Connect lets apps read in the background at all (Android 15+, recent Health Connect). */
    private fun offersBackgroundReads(client: HealthConnectClient): Boolean = try {
        client.features.getFeatureStatus(HealthConnectFeatures.FEATURE_READ_HEALTH_DATA_IN_BACKGROUND) ==
            HealthConnectFeatures.FEATURE_STATUS_AVAILABLE
    } catch (e: Exception) {
        false
    }

    /** `health.open`: the app's Health Connect permissions, or the store page when Health Connect is missing. */
    suspend fun open(context: Context): JSONObject {
        val intents = when (sdkStatus(context)) {
            // The per-app permissions page (MANAGE_HEALTH_PERMISSIONS) is for system apps only: the data and
            // access screen, then Health Connect's home.
            HealthConnectClient.SDK_AVAILABLE -> listOf(
                HealthConnectClient.getHealthConnectManageDataIntent(context),
                Intent(HealthConnectClient.ACTION_HEALTH_CONNECT_SETTINGS),
            )
            HealthConnectClient.SDK_UNAVAILABLE_PROVIDER_UPDATE_REQUIRED -> listOf(
                Intent(
                    Intent.ACTION_VIEW,
                    "market://details?id=$HC_PACKAGE&url=healthconnect%3A%2F%2Fonboarding".toUri(),
                ).setPackage("com.android.vending"),
                Intent(Intent.ACTION_VIEW, "https://play.google.com/store/apps/details?id=$HC_PACKAGE".toUri()),
            )
            else -> throw BridgeError.unavailable(L10n.tr("Health Connect недоступен на этом телефоне", "Health Connect isn't available on this phone"))
        }
        withContext(Dispatchers.Main) {
            val host = Foreground.current()
            val starter: Context = host ?: context
            val opened = intents.any { intent ->
                try {
                    if (host == null) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    starter.startActivity(intent)
                    true
                } catch (e: ActivityNotFoundException) {
                    false
                } catch (e: SecurityException) {
                    false
                }
            }
            if (!opened) throw BridgeError.unavailable(L10n.tr("Не удалось открыть Health Connect", "Couldn't open Health Connect"))
        }
        return JSONObject()
    }

    private fun nutrition(m: JSONObject): NutritionRecord {
        val start = Instant.ofEpochMilli(m.getLong("at_ms"))
        val end = start.plusSeconds(60)
        val rules = ZoneId.systemDefault().rules
        return NutritionRecord(
            startTime = start,
            startZoneOffset = rules.getOffset(start),
            endTime = end,
            endZoneOffset = rules.getOffset(end),
            metadata = Metadata.manualEntry(
                clientRecordId = m.getString("sync_id"),
                clientRecordVersion = m.getLong("version"),
            ),
            name = m.optString("name", "").trim().take(MAX_NAME).ifEmpty { null },
            mealType = HealthScopes.mealType(m.optString("meal_type", "unknown")),
            energy = nonNegative(m, "kcal")?.let { Energy.kilocalories(it) },
            protein = nonNegative(m, "protein_g")?.let { Mass.grams(it) },
            totalFat = nonNegative(m, "fat_g")?.let { Mass.grams(it) },
            totalCarbohydrate = nonNegative(m, "carbs_g")?.let { Mass.grams(it) },
            dietaryFiber = nonNegative(m, "fiber_g")?.let { Mass.grams(it) },
        )
    }

    private fun hydration(w: JSONObject): HydrationRecord {
        val start = Instant.ofEpochMilli(w.getLong("at_ms"))
        val end = start.plusSeconds(60)
        val rules = ZoneId.systemDefault().rules
        val ml = w.getDouble("ml")
        if (ml <= 0) throw BridgeError.invalidArgs(L10n.tr("Объём воды должен быть больше нуля", "The amount of water must be above zero"))
        return HydrationRecord(
            startTime = start,
            startZoneOffset = rules.getOffset(start),
            endTime = end,
            endZoneOffset = rules.getOffset(end),
            volume = Volume.milliliters(ml),
            metadata = Metadata.manualEntry(
                clientRecordId = w.getString("sync_id"),
                clientRecordVersion = w.getLong("version"),
            ),
        )
    }

    /** A nutrient value: absent stays unknown (null), a negative or NaN one is clamped to zero. */
    private fun nonNegative(o: JSONObject, key: String): Double? {
        if (!o.has(key) || o.isNull(key)) return null
        val v = o.optDouble(key, 0.0)
        return if (v.isNaN() || v < 0) 0.0 else v
    }

    /** Health Connect's exercise type → a platform name for `ImportWorkouts` (proto `activity_type`). */
    fun exerciseName(type: Int): String = when (type) {
        ExerciseSessionRecord.EXERCISE_TYPE_RUNNING -> "running"
        ExerciseSessionRecord.EXERCISE_TYPE_RUNNING_TREADMILL -> "running_treadmill"
        ExerciseSessionRecord.EXERCISE_TYPE_WALKING -> "walking"
        ExerciseSessionRecord.EXERCISE_TYPE_HIKING -> "hiking"
        ExerciseSessionRecord.EXERCISE_TYPE_BIKING -> "biking"
        ExerciseSessionRecord.EXERCISE_TYPE_BIKING_STATIONARY -> "biking_stationary"
        ExerciseSessionRecord.EXERCISE_TYPE_SWIMMING_POOL -> "swimming_pool"
        ExerciseSessionRecord.EXERCISE_TYPE_SWIMMING_OPEN_WATER -> "swimming_open_water"
        ExerciseSessionRecord.EXERCISE_TYPE_ELLIPTICAL -> "elliptical"
        ExerciseSessionRecord.EXERCISE_TYPE_ROWING_MACHINE -> "rowing_machine"
        ExerciseSessionRecord.EXERCISE_TYPE_ROWING -> "rowing"
        ExerciseSessionRecord.EXERCISE_TYPE_STAIR_CLIMBING -> "stair_climbing"
        ExerciseSessionRecord.EXERCISE_TYPE_STAIR_CLIMBING_MACHINE -> "stair_climbing_machine"
        ExerciseSessionRecord.EXERCISE_TYPE_STRENGTH_TRAINING -> "strength_training"
        ExerciseSessionRecord.EXERCISE_TYPE_WEIGHTLIFTING -> "weightlifting"
        ExerciseSessionRecord.EXERCISE_TYPE_CALISTHENICS -> "calisthenics"
        ExerciseSessionRecord.EXERCISE_TYPE_HIGH_INTENSITY_INTERVAL_TRAINING -> "hiit"
        ExerciseSessionRecord.EXERCISE_TYPE_YOGA -> "yoga"
        ExerciseSessionRecord.EXERCISE_TYPE_PILATES -> "pilates"
        ExerciseSessionRecord.EXERCISE_TYPE_DANCING -> "dancing"
        ExerciseSessionRecord.EXERCISE_TYPE_SKIING -> "skiing"
        ExerciseSessionRecord.EXERCISE_TYPE_SNOWBOARDING -> "snowboarding"
        ExerciseSessionRecord.EXERCISE_TYPE_SKATING -> "skating"
        ExerciseSessionRecord.EXERCISE_TYPE_TENNIS -> "tennis"
        ExerciseSessionRecord.EXERCISE_TYPE_FOOTBALL_AMERICAN -> "football_american"
        ExerciseSessionRecord.EXERCISE_TYPE_SOCCER -> "soccer"
        ExerciseSessionRecord.EXERCISE_TYPE_BASKETBALL -> "basketball"
        ExerciseSessionRecord.EXERCISE_TYPE_VOLLEYBALL -> "volleyball"
        ExerciseSessionRecord.EXERCISE_TYPE_BOXING -> "boxing"
        ExerciseSessionRecord.EXERCISE_TYPE_MARTIAL_ARTS -> "martial_arts"
        ExerciseSessionRecord.EXERCISE_TYPE_EXERCISE_CLASS -> "exercise_class"
        ExerciseSessionRecord.EXERCISE_TYPE_STRETCHING -> "stretching"
        else -> "other"
    }
}
