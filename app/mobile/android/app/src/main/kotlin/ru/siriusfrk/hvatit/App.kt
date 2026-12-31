package ru.siriusfrk.hvatit

import android.app.Activity
import android.app.Application
import android.os.Bundle
import android.util.Log
import androidx.work.Configuration
import java.lang.ref.WeakReference

/**
 * Process start, whatever starts it (the launcher, a notification action, a WorkManager worker, the media job, a
 * boot broadcast): loads the Rust library and hands it the Context, creates the notification channels, re-arms
 * what Android forgets.
 */
class App : Application(), Configuration.Provider {
    override fun onCreate() {
        super.onCreate()
        registerActivityLifecycleCallbacks(Foreground)
        L10n.load(this)
        NotifyBridge.createChannels(this)
        NativeBridge.init(this)
        BackgroundBridge.onProcessStart(this)
    }

    /**
     * WorkManager is initialised on demand from here (its startup initializer is removed in the manifest) so its
     * JobScheduler ids stay clear of the app's own media jobs ([MEDIA_JOB_ID], [MEDIA_JOB_ID_ALT]).
     */
    override val workManagerConfiguration: Configuration
        get() = Configuration.Builder()
            .setJobSchedulerJobIdRange(WORK_JOB_ID_FIRST, WORK_JOB_ID_LAST)
            .setMinimumLoggingLevel(if (BuildConfig.DEBUG) Log.INFO else Log.WARN)
            .build()

    companion object {
        const val WORK_JOB_ID_FIRST = 100_000
        const val WORK_JOB_ID_LAST = 1_000_000

        /** JobScheduler ids of the MediaStore content-URI job (auto flavor, [MediaJobs]), outside WorkManager's range. */
        const val MEDIA_JOB_ID = 7_401
        const val MEDIA_JOB_ID_ALT = 7_403
    }
}

/**
 * Which Activity of ours is on screen: interactive operations (browser, permission prompts, pickers) start from it
 * and fail with `unavailable` when there is none, instead of launching from the background (which Android blocks).
 */
object Foreground : Application.ActivityLifecycleCallbacks {
    @Volatile
    private var top: WeakReference<Activity>? = null

    fun current(): Activity? = top?.get()?.takeIf { !it.isFinishing && !it.isDestroyed }

    override fun onActivityCreated(activity: Activity, savedInstanceState: Bundle?) {}

    override fun onActivityStarted(activity: Activity) {
        if (current() == null) top = WeakReference(activity)
    }

    override fun onActivityResumed(activity: Activity) {
        top = WeakReference(activity)
        if (activity is MainActivity) AuthBridge.onMainResumed()
    }

    override fun onActivityPaused(activity: Activity) {
        if (activity is MainActivity) AuthBridge.onMainPaused()
    }

    override fun onActivityStopped(activity: Activity) {
        if (top?.get() === activity) top = null
    }

    override fun onActivitySaveInstanceState(activity: Activity, outState: Bundle) {}

    override fun onActivityDestroyed(activity: Activity) {
        if (top?.get() === activity) top = null
    }
}
