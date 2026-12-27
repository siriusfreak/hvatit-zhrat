package ru.siriusfrk.hvatit

import android.content.Context
import android.util.Log
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import org.json.JSONObject
import java.util.concurrent.TimeUnit

/**
 * `bg.*`: when the Rust core runs without the UI. A unique periodic [SyncWorker] (hourly, with network: uploads,
 * drafts, Health sync, reminder re-plan) and, in the `auto` flavor with photo access, the MediaStore content-URI
 * job ([LibraryScanner.scheduleContentJob]) that reacts to new pictures within minutes.
 *
 * `processing` (iOS: a BGProcessingTask while photos wait) has no job of its own here: the media job is armed on
 * every `bg.schedule` whatever it says, and what waits is picked up by the next pass of either.
 */
object BackgroundBridge {
    private const val TAG = "hvatit"
    private const val SYNC_WORK = "sync"
    private const val PERIOD_MIN = 60L
    private const val FLEX_MIN = 15L

    fun schedule(context: Context, a: JSONObject): JSONObject {
        // The first run waits refresh_after_ms (WorkManager's minimum is 15 min), then hourly.
        val firstDelayMs = a.optLong("refresh_after_ms", PERIOD_MIN * 60_000).coerceIn(15 * 60_000L, PERIOD_MIN * 60_000)
        val work = PeriodicWorkRequestBuilder<SyncWorker>(PERIOD_MIN, TimeUnit.MINUTES, FLEX_MIN, TimeUnit.MINUTES)
            .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
            .setInitialDelay(firstDelayMs, TimeUnit.MILLISECONDS)
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 10, TimeUnit.MINUTES)
            .setInputData(workDataOf(SyncWorker.KEY_REASON to "periodic"))
            .build()
        // UPDATE keeps the running schedule (no reset of the period on every app start).
        WorkManager.getInstance(context).enqueueUniquePeriodicWork(SYNC_WORK, ExistingPeriodicWorkPolicy.UPDATE, work)
        // Arms only when no media job is pending: called at the end of every pass, the media job's own included.
        LibraryScanner.scheduleContentJob(context)
        return JSONObject()
    }

    fun cancel(context: Context): JSONObject {
        WorkManager.getInstance(context).cancelUniqueWork(SYNC_WORK)
        LibraryScanner.cancelContentJob(context)
        return JSONObject()
    }

    /** A one-off run soon (a clock change: reminders must be re-planned), no network required. */
    fun runSoon(context: Context, reason: String) {
        val work = OneTimeWorkRequestBuilder<SyncWorker>()
            .setInputData(workDataOf(SyncWorker.KEY_REASON to reason))
            .build()
        WorkManager.getInstance(context).enqueueUniqueWork("once-$reason", ExistingWorkPolicy.REPLACE, work)
    }

    /**
     * Process start: the content-URI job is not persisted across reboots. A process started for that very job finds
     * it pending and leaves it alone.
     */
    fun onProcessStart(context: Context) = rearm(context)

    fun rearm(context: Context) {
        try {
            LibraryScanner.rearmContentJob(context)
        } catch (e: Exception) {
            Log.w(TAG, "media job not re-armed", e)
        }
    }
}

/** A headless run of the Rust core (`hz_core::background::run`), on WorkManager's thread. */
class SyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val reason = inputData.getString(KEY_REASON) ?: "periodic"
        // WorkManager stops a worker after 10 minutes; the core stops early near its deadline.
        val report = NativeBridge.backgroundRun(applicationContext, reason, System.currentTimeMillis() + RUN_BUDGET_MS)
        report.optJSONObject("error")?.let { Log.w("hvatit", "background run '$reason' failed: $it") }
        // `retry`: the deadline cut the run short or the network failed; anything else waits for the next period.
        return if (report.optBoolean("retry", false) && runAttemptCount < 3) Result.retry() else Result.success()
    }

    companion object {
        const val KEY_REASON = "reason"
        private const val RUN_BUDGET_MS = 9 * 60 * 1000L
    }
}
