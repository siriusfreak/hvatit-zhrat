package ru.siriusfrk.hvatit

import android.Manifest
import android.annotation.SuppressLint
import android.app.AlarmManager
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import androidx.work.Constraints
import androidx.work.ExistingWorkPolicy
import androidx.work.ForegroundInfo
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.WorkManager
import androidx.work.Worker
import androidx.work.WorkerParameters
import androidx.work.workDataOf
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * `notify.*`: local notifications. A schedule is a persisted list plus one inexact alarm per item
 * (`AlarmManager.setWindow`, 10 min window: no exact-alarm permission); [NotificationReceiver] posts the item when
 * its alarm fires and [BootReceiver] re-arms the list after a reboot, an update or a clock/zone change. Taps open
 * [MainActivity] (event `notification`, action `open`); «Записать все» on a drafts notification runs the Rust core
 * headless ([ConfirmAllWorker], reason `confirm_all:<payload>`: exactly the drafts that notification named).
 */
object NotifyBridge {
    private const val TAG = "hvatit"
    private const val PREFS = "hvatit_notify"
    private const val KEY_REQUESTED = "requested"
    private const val SCHEDULE_FILE = "hz-notify-schedule.json"
    private const val WINDOW_MS = 10 * 60 * 1000L

    const val EXTRA_ID = "ru.siriusfrk.hvatit.notification.id"
    const val EXTRA_PAYLOAD = "ru.siriusfrk.hvatit.notification.payload"
    const val ACTION_OPEN = "ru.siriusfrk.hvatit.action.OPEN_NOTIFICATION"
    const val ACTION_FIRE = "ru.siriusfrk.hvatit.action.NOTIFY_FIRE"
    const val ACTION_CONFIRM_ALL = "ru.siriusfrk.hvatit.action.CONFIRM_ALL"
    const val ACTION_DISMISS = "ru.siriusfrk.hvatit.action.NOTIFY_DISMISS"

    private val lock = Any()

    fun createChannels(context: Context) {
        val nm = context.getSystemService(NotificationManager::class.java) ?: return
        nm.createNotificationChannels(
            listOf(
                NotificationChannel(
                    NotificationPlan.CHANNEL_REMINDERS,
                    L10n.string(context, R.string.channel_reminders),
                    NotificationManager.IMPORTANCE_DEFAULT,
                ).apply { description = L10n.string(context, R.string.channel_reminders_desc) },
                NotificationChannel(
                    NotificationPlan.CHANNEL_DRAFTS,
                    L10n.string(context, R.string.channel_drafts),
                    NotificationManager.IMPORTANCE_DEFAULT,
                ).apply { description = L10n.string(context, R.string.channel_drafts_desc) },
                NotificationChannel(
                    NotificationPlan.CHANNEL_SUMMARY,
                    L10n.string(context, R.string.channel_summary),
                    NotificationManager.IMPORTANCE_LOW,
                ).apply { description = L10n.string(context, R.string.channel_summary_desc) },
            ),
        )
    }

    fun status(context: Context): JSONObject = JSONObject().put("status", access(context))

    private fun access(context: Context): String {
        if (NotificationManagerCompat.from(context).areNotificationsEnabled()) return "authorized"
        val askable = Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED &&
            !context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY_REQUESTED, false)
        return if (askable) "not_determined" else "denied"
    }

    suspend fun request(context: Context): JSONObject {
        if (Build.VERSION.SDK_INT >= 33 &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            ProxyActivity.requestPermissions(context, arrayOf(Manifest.permission.POST_NOTIFICATIONS))
            context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit { putBoolean(KEY_REQUESTED, true) }
        }
        return status(context)
    }

    /** `notify.schedule`: replaces every pending notification scheduled before. */
    fun schedule(context: Context, a: JSONObject): JSONObject {
        val wanted = NotificationPlan.select(NotificationPlan.parse(a.getJSONArray("items")), System.currentTimeMillis())
        synchronized(lock) {
            load(context).forEach { disarm(context, it.id) }
            save(context, wanted)
            wanted.forEach { arm(context, it) }
        }
        return JSONObject().put("scheduled", wanted.size)
    }

    /** `notify.show`: now. */
    fun show(context: Context, a: JSONObject): JSONObject {
        val item = LocalNotification.fromJson(a.getJSONObject("item"))
        if (!post(context, item)) throw BridgeError.denied(L10n.tr("Уведомления выключены", "Notifications are off"))
        return JSONObject()
    }

    fun cancelAll(context: Context): JSONObject {
        synchronized(lock) {
            load(context).forEach { disarm(context, it.id) }
            save(context, emptyList())
        }
        NotificationManagerCompat.from(context).cancelAll()
        return JSONObject()
    }

    /** After a reboot, an app update or a clock change: the alarms of the persisted schedule again. */
    fun rearm(context: Context) {
        synchronized(lock) {
            val items = NotificationPlan.select(load(context), System.currentTimeMillis())
            save(context, items)
            items.forEach { arm(context, it) }
            Log.i(TAG, "re-armed ${items.size} notifications")
        }
    }

    /** An alarm fired: post the item if it is still in the schedule. */
    internal fun fire(context: Context, id: String) {
        val item = synchronized(lock) {
            val items = load(context)
            items.firstOrNull { it.id == id }?.also { save(context, items.filter { i -> i.id != id }) }
        }
        if (item == null) {
            Log.i(TAG, "alarm $id: no longer scheduled")
            return
        }
        if (!post(context, item)) Log.w(TAG, "notification $id not shown: notifications are off")
    }

    /** Posts [item] now; false when the person turned notifications off. */
    @SuppressLint("MissingPermission") // checked: areNotificationsEnabled() is false without POST_NOTIFICATIONS
    internal fun post(context: Context, item: LocalNotification): Boolean {
        val nm = NotificationManagerCompat.from(context)
        if (!nm.areNotificationsEnabled()) return false
        val now = System.currentTimeMillis()
        val open = Intent(context, MainActivity::class.java)
            .setAction(ACTION_OPEN)
            .putExtra(EXTRA_ID, item.id)
            .putExtra(EXTRA_PAYLOAD, item.payload)
            .identified("open:${item.id}")
        val builder = NotificationCompat.Builder(context, item.channel)
            .setSmallIcon(R.drawable.ic_stat_hvatit)
            .setColor(ContextCompat.getColor(context, R.color.hz_tomato))
            .setContentTitle(item.title)
            .setContentText(item.body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(item.body))
            .setWhen(if (item.atMs in 1..now) item.atMs else now)
            .setShowWhen(true)
            .setAutoCancel(true)
            .setCategory(if (item.category == "drafts") NotificationCompat.CATEGORY_STATUS else NotificationCompat.CATEGORY_REMINDER)
            .setContentIntent(
                PendingIntent.getActivity(context, requestCode("open", item.id), open, PENDING_FLAGS),
            )
            .setDeleteIntent(broadcast(context, ACTION_DISMISS, item))
        if (item.thread.isNotEmpty()) builder.setGroup(item.thread)
        if (item.category == "drafts") {
            builder.addAction(0, L10n.string(context, R.string.notify_confirm_all), broadcast(context, ACTION_CONFIRM_ALL, item))
        }
        nm.notify(item.id, 0, builder.build())
        return true
    }

    private fun arm(context: Context, item: LocalNotification) {
        val am = context.getSystemService(AlarmManager::class.java) ?: return
        val at = maxOf(item.atMs, System.currentTimeMillis())
        am.setWindow(AlarmManager.RTC_WAKEUP, at, WINDOW_MS, fireIntent(context, item.id, create = true)!!)
    }

    private fun disarm(context: Context, id: String) {
        val pi = fireIntent(context, id, create = false) ?: return
        context.getSystemService(AlarmManager::class.java)?.cancel(pi)
        pi.cancel()
    }

    private fun fireIntent(context: Context, id: String, create: Boolean): PendingIntent? {
        val intent = Intent(context, NotificationReceiver::class.java)
            .setAction(ACTION_FIRE)
            .putExtra(EXTRA_ID, id)
            .identified("fire:$id")
        val flags = if (create) PENDING_FLAGS else PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_NO_CREATE
        return PendingIntent.getBroadcast(context, requestCode("fire", id), intent, flags)
    }

    private fun broadcast(context: Context, action: String, item: LocalNotification): PendingIntent {
        val intent = Intent(context, NotificationReceiver::class.java)
            .setAction(action)
            .putExtra(EXTRA_ID, item.id)
            .putExtra(EXTRA_PAYLOAD, item.payload)
            .identified("$action:${item.id}")
        return PendingIntent.getBroadcast(context, requestCode(action, item.id), intent, PENDING_FLAGS)
    }

    private const val PENDING_FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT

    /** Distinct PendingIntents per notification: the identifier (API 29+) and the request code. */
    private fun requestCode(kind: String, id: String): Int = "$kind/$id".hashCode()

    private fun Intent.identified(identifier: String): Intent {
        if (Build.VERSION.SDK_INT >= 29) setIdentifier(identifier)
        return this
    }

    private fun file(context: Context) = File(context.noBackupFilesDir, SCHEDULE_FILE)

    private fun load(context: Context): List<LocalNotification> {
        val f = file(context)
        if (!f.isFile) return emptyList()
        return try {
            NotificationPlan.parse(JSONArray(f.readText()))
        } catch (e: Exception) {
            Log.w(TAG, "notification schedule unreadable: dropped", e)
            emptyList()
        }
    }

    private fun save(context: Context, items: List<LocalNotification>) {
        val f = file(context)
        val tmp = File(f.parentFile, "$SCHEDULE_FILE.tmp")
        tmp.writeText(NotificationPlan.toJson(items).toString())
        if (!tmp.renameTo(f)) throw BridgeError.internal(L10n.tr("Не удалось сохранить расписание уведомлений", "Couldn't save the notification schedule"))
    }
}

/** Alarms and notification actions. */
class NotificationReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val id = intent.getStringExtra(NotifyBridge.EXTRA_ID) ?: return
        val payload = intent.getStringExtra(NotifyBridge.EXTRA_PAYLOAD) ?: ""
        when (intent.action) {
            NotifyBridge.ACTION_FIRE -> NotifyBridge.fire(context, id)
            NotifyBridge.ACTION_CONFIRM_ALL -> {
                NotificationManagerCompat.from(context).cancel(id, 0)
                ConfirmAllWorker.enqueue(context, id, payload)
            }
            NotifyBridge.ACTION_DISMISS -> NativeBridge.event(
                JSONObject().put("type", "notification").put("id", id).put("payload", payload).put("action", "dismiss"),
            )
        }
    }
}

/** Reboot, app update, clock or time zone change: alarms are gone or the wall clock moved. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        when (intent.action) {
            Intent.ACTION_BOOT_COMPLETED, Intent.ACTION_MY_PACKAGE_REPLACED,
            Intent.ACTION_TIME_CHANGED, Intent.ACTION_TIMEZONE_CHANGED -> {
                NotifyBridge.rearm(context)
                BackgroundBridge.rearm(context)
                // Reminders are planned in local wall-clock time: let the core re-plan them.
                if (intent.action == Intent.ACTION_TIMEZONE_CHANGED || intent.action == Intent.ACTION_TIME_CHANGED) {
                    BackgroundBridge.runSoon(context, "time_changed")
                }
            }
        }
    }
}

/**
 * «Записать все»: an expedited one-off run of the Rust core with reason `confirm_all:<payload>`; the payload of
 * the tapped notification (`hvatit://inbox?drafts=12:3,15:1`) names the drafts and the versions it showed, and only
 * those are confirmed. The core posts the result as a notification.
 */
class ConfirmAllWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        val payload = inputData.getString(KEY_PAYLOAD) ?: ""
        val report = NativeBridge.backgroundRun(
            applicationContext, reason(payload), System.currentTimeMillis() + RUN_BUDGET_MS,
        )
        val error = report.optJSONObject("error")
        return when {
            error == null -> Result.success()
            report.optBoolean("retry", false) && runAttemptCount < 3 -> Result.retry()
            else -> {
                Log.w("hvatit", "confirm_all failed: $error")
                Result.failure()
            }
        }
    }

    /** API ≤ 30 runs expedited work as a foreground service, which needs a notification. */
    override fun getForegroundInfo(): ForegroundInfo {
        val n = NotificationCompat.Builder(applicationContext, NotificationPlan.CHANNEL_DRAFTS)
            .setSmallIcon(R.drawable.ic_stat_hvatit)
            .setContentTitle(L10n.string(applicationContext, R.string.notify_confirming))
            .setOngoing(true)
            .setSilent(true)
            .build()
        return ForegroundInfo(FOREGROUND_ID, n)
    }

    companion object {
        private const val REASON = "confirm_all"
        private const val KEY_ID = "notification_id"
        private const val KEY_PAYLOAD = "payload"
        private const val FOREGROUND_ID = 7402
        private const val RUN_BUDGET_MS = 2 * 60 * 1000L

        /**
         * A drafts notification names at most 50 drafts (≈ 2 KB); WorkManager's input data holds 10 KB. Anything
         * longer is not a payload of ours.
         */
        private const val MAX_PAYLOAD = 4096

        /** The reason `nativeBackgroundRun` gets: `confirm_all:<payload>` (hz-mobile android/background.rs). */
        fun reason(payload: String): String = if (payload.isEmpty()) REASON else "$REASON:$payload"

        /**
         * One unique work per notification: a second tap on the same one is dropped, while taps on two
         * notifications both run, each confirming only the drafts its own notification named.
         */
        fun enqueue(context: Context, notificationId: String, payload: String) {
            if (payload.length > MAX_PAYLOAD) {
                // Never fall back to «everything notified lately»: confirm only what the person saw.
                Log.w("hvatit", "confirm_all of $notificationId ignored: payload of ${payload.length} chars")
                return
            }
            val work = OneTimeWorkRequestBuilder<ConfirmAllWorker>()
                .setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
                .setConstraints(Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build())
                .setInputData(workDataOf(KEY_ID to notificationId, KEY_PAYLOAD to payload))
                .build()
            WorkManager.getInstance(context).enqueueUniqueWork("$REASON:$notificationId", ExistingWorkPolicy.KEEP, work)
        }
    }
}
