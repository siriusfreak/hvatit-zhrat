package ru.siriusfrk.hvatit

import android.app.job.JobInfo
import android.app.job.JobParameters
import android.app.job.JobScheduler
import android.app.job.JobService
import android.content.ComponentName
import android.content.Context
import android.provider.MediaStore
import android.util.Log
import androidx.core.content.edit

/**
 * `auto` flavor: wakes the app when new pictures land in MediaStore (a content-URI trigger, batched: 1 min after the
 * last change, at most 10 min late) and runs the Rust core headless (`nativeBackgroundRun(reason = "photos")`:
 * scan, classify, upload, submit settled groups).
 *
 * A content-trigger job fires once and is not persisted, so one must always be waiting. Scheduling an id again
 * replaces that job and stops it when it runs, which at a cold start for the job cancels it before it is bound. So
 * nothing schedules an id that is pending, and two ids take turns ([MediaJobs]): a job arms the other id before its
 * pass (pictures taken during the pass wake that one) and checks again after it.
 */
class MediaScanJobService : JobService() {
    override fun onStartJob(params: JobParameters): Boolean {
        val app = applicationContext
        val id = params.jobId
        val changed = params.triggeredContentUris?.size ?: 0
        started(app, id)
        Thread({
            try {
                val report = NativeBridge.backgroundRun(app, "photos", System.currentTimeMillis() + RUN_BUDGET_MS)
                Log.i(TAG, "media job $id ($changed changes): ${report.optJSONObject("error") ?: "ok"}")
            } catch (t: Throwable) {
                Log.e(TAG, "media job failed", t)
            } finally {
                finished(app, id)
                jobFinished(params, false)
            }
        }, "hz-media-job").start()
        return true
    }

    /**
     * The system stops the job (quota, standby): the native run ends at its own deadline and [finished] arms the next
     * id; asking for a retry as well costs at most one extra pass.
     */
    override fun onStopJob(params: JobParameters): Boolean = true

    companion object {
        private const val TAG = "hvatit"
        private const val PREFS = "hvatit_bg"
        private const val KEY_WANTED = "media_job"

        /** JobScheduler gives a job 10 minutes; the core stops early near its deadline. */
        private const val RUN_BUDGET_MS = 9 * 60 * 1000L

        /** The media jobs running in this process (both ids run here); guards every arm decision. */
        private val running = mutableSetOf<Int>()

        /** `bg.schedule`: from now on a media job waits whenever the library may be read. */
        fun enable(context: Context) {
            prefs(context).edit { putBoolean(KEY_WANTED, true) }
            rearm(context)
        }

        /** `bg.cancel` (signed out): no media job until the next `bg.schedule`. */
        fun disable(context: Context) {
            synchronized(running) {
                prefs(context).edit { putBoolean(KEY_WANTED, false) }
                MediaJobs.IDS.forEach { scheduler(context).cancel(it) }
            }
        }

        /**
         * Process start, boot, `bg.schedule`: the first id when neither is pending (a pending job includes the one
         * this process may have been started for). Without photo access the jobs could do nothing: both go.
         */
        fun rearm(context: Context) {
            synchronized(running) {
                if (!isWanted(context)) return
                if (!LibraryScanner.canRead(context)) {
                    MediaJobs.IDS.forEach { scheduler(context).cancel(it) }
                    return
                }
                val pending = MediaJobs.IDS.filter { scheduler(context).getPendingJob(it) != null }.toSet()
                MediaJobs.toArm(pending)?.let { schedule(context, it) }
            }
        }

        private fun started(context: Context, id: Int) {
            synchronized(running) {
                running += id
                if (isWanted(context) && LibraryScanner.canRead(context)) armIfIdle(context, MediaJobs.other(id))
            }
        }

        private fun finished(context: Context, id: Int) {
            synchronized(running) {
                running -= id
                if (!isWanted(context) || !LibraryScanner.canRead(context)) return
                when (MediaJobs.afterPass(otherRunning = MediaJobs.other(id) in running)) {
                    // The other job is mid-pass and may have scanned before the latest pictures. This pass is
                    // over, so its id waits for the next change (scheduling it stops this instance, done anyway).
                    MediaJobs.AfterPass.REARM_SELF -> schedule(context, id)
                    MediaJobs.AfterPass.ARM_OTHER -> armIfIdle(context, MediaJobs.other(id))
                }
            }
        }

        private fun armIfIdle(context: Context, id: Int) {
            if (scheduler(context).getPendingJob(id) == null) schedule(context, id)
        }

        private fun schedule(context: Context, id: Int) {
            val job = JobInfo.Builder(id, ComponentName(context, MediaScanJobService::class.java))
                .addTriggerContentUri(
                    JobInfo.TriggerContentUri(
                        MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                        JobInfo.TriggerContentUri.FLAG_NOTIFY_FOR_DESCENDANTS,
                    ),
                )
                .setTriggerContentUpdateDelay(60_000)
                .setTriggerContentMaxDelay(10 * 60_000)
                .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                .build()
            val result = scheduler(context).schedule(job)
            if (result != JobScheduler.RESULT_SUCCESS) Log.w(TAG, "media job $id not scheduled ($result)")
        }

        private fun isWanted(context: Context): Boolean = prefs(context).getBoolean(KEY_WANTED, false)

        private fun scheduler(context: Context) = context.getSystemService(JobScheduler::class.java)

        private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    }
}
