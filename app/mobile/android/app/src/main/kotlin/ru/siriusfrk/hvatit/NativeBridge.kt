package ru.siriusfrk.hvatit

import android.content.Context
import android.util.Log
import kotlinx.coroutines.CoroutineExceptionHandler
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import org.json.JSONObject

/**
 * The one door between Rust and Kotlin (app/mobile/BRIDGE.md).
 *
 * Rust → Kotlin: [call] (static, from any thread, returns at once). Every operation runs in a coroutine on
 * [Dispatchers.IO] (operations that need the UI thread or an Activity switch themselves) and answers exactly once
 * through [nativeResult]. Kotlin → Rust: [nativeEvent] for unsolicited events, [nativeBackgroundRun] for a headless
 * run from a worker, a job or a receiver.
 *
 * The library is loaded and [nativeInit] called by [init] from [App.onCreate], so it is there for every process
 * start (an Activity, a WorkManager worker, an alarm): Rust keeps the JavaVM, this class and the application
 * Context from that call and never needs FindClass on its own threads.
 */
object NativeBridge {
    private const val TAG = "hvatit"
    private const val LIBRARY = "hvatit_mobile"

    @Volatile
    private var appContext: Context? = null

    /** Whether libhvatit_mobile.so is loaded and initialised. */
    @Volatile
    var loaded = false
        private set

    private val scope = CoroutineScope(
        SupervisorJob() + Dispatchers.IO + CoroutineExceptionHandler { _, t -> Log.e(TAG, "bridge coroutine failed", t) },
    )

    /** Loads the library and hands Rust the application Context. Idempotent; true when the bridge is usable. */
    @Synchronized
    fun init(context: Context): Boolean {
        val app = context.applicationContext ?: context
        if (appContext == null) appContext = app
        if (!loaded) {
            try {
                System.loadLibrary(LIBRARY)
                nativeInit(app)
                loaded = true
            } catch (e: UnsatisfiedLinkError) {
                Log.e(TAG, "lib$LIBRARY.so is not usable: the app needs its native library", e)
            }
        }
        return loaded
    }

    /** The application Context (set by [init] before Rust can call anything). */
    fun context(): Context = appContext ?: throw IllegalStateException("NativeBridge.init was not called")

    /**
     * Rust → Kotlin: run [op] with the JSON [args]; the answer goes to `nativeResult(token, json)` exactly once.
     * Called from Rust threads (tokio workers, the gpui thread): never blocks them.
     */
    @JvmStatic
    fun call(op: String, args: String, token: Long) {
        scope.launch {
            val result = try {
                Ops.dispatch(context(), op, BridgeJson.args(args))
            } catch (t: Throwable) {
                if (t !is BridgeError) Log.w(TAG, "$op failed", t)
                BridgeJson.fromThrowable(t)
            }
            deliver(token, result)
        }
    }

    private fun deliver(token: Long, result: JSONObject) {
        try {
            nativeResult(token, result.toString())
        } catch (t: Throwable) {
            Log.e(TAG, "nativeResult($token) failed", t)
        }
    }

    /** Kotlin → Rust: an event of BRIDGE.md "Events" (`{"type": …}`). Dropped when the library is not loaded. */
    fun event(json: JSONObject) {
        if (!loaded) {
            Log.w(TAG, "event ${json.optString("type")} dropped: native library not loaded")
            return
        }
        try {
            nativeEvent(json.toString())
        } catch (t: Throwable) {
            Log.e(TAG, "nativeEvent failed", t)
        }
    }

    /**
     * Kotlin → Rust: the window's free part changed (system bars, display cutout, keyboard), in pixels from each edge.
     * hz-ui keeps its content inside it. Dropped when the library is not loaded.
     */
    fun insets(left: Int, top: Int, right: Int, bottom: Int) {
        if (!loaded) return
        try {
            nativeInsets(left, top, right, bottom)
        } catch (t: Throwable) {
            Log.e(TAG, "nativeInsets failed", t)
        }
    }

    /** Kotlin → Rust: the person switched the system's animations off (hz-ui then moves nothing). */
    fun system(reduceMotion: Boolean) {
        if (!loaded) return
        try {
            nativeSystem(reduceMotion)
        } catch (t: Throwable) {
            Log.e(TAG, "nativeSystem failed", t)
        }
    }

    /**
     * Java → Rust: the IME event that follows is the keyboard's Return. gpui-mobile has one key for it and for Back;
     * hz-ui presses Enter for the first and goes back for the second.
     */
    @JvmStatic
    fun returnPressed() {
        if (!loaded) return
        try {
            nativeReturn()
        } catch (t: Throwable) {
            Log.e(TAG, "nativeReturn failed", t)
        }
    }

    /**
     * Kotlin → Rust: MainActivity has the window focus again, so Rust checks that gpui knows its window is active.
     * Dropped when the library is not loaded.
     */
    fun windowFocused() {
        if (!loaded) return
        try {
            nativeWindowFocused()
        } catch (t: Throwable) {
            Log.e(TAG, "nativeWindowFocused failed", t)
        }
    }

    /**
     * A headless run of the Rust core (`hz_core::background::run`): blocks the calling worker thread until it
     * finishes or [deadlineMs] (epoch milliseconds) passes. Returns Rust's JSON report or an error object.
     */
    fun backgroundRun(context: Context, reason: String, deadlineMs: Long): JSONObject {
        if (!init(context)) return BridgeJson.error("unavailable", L10n.tr("Нет нативной библиотеки", "No native library"))
        return try {
            val out = nativeBackgroundRun(context.applicationContext, reason, deadlineMs)
            if (out.isNullOrBlank()) BridgeJson.error("internal", L10n.tr("Пустой ответ фонового запуска", "Empty answer from the background run")) else JSONObject(out)
        } catch (t: Throwable) {
            Log.e(TAG, "background run '$reason' failed", t)
            BridgeJson.fromThrowable(t)
        }
    }

    @JvmStatic
    external fun nativeInit(context: Context)

    @JvmStatic
    external fun nativeResult(token: Long, json: String)

    @JvmStatic
    external fun nativeEvent(json: String)

    @JvmStatic
    external fun nativeInsets(left: Int, top: Int, right: Int, bottom: Int)

    @JvmStatic
    external fun nativeWindowFocused()

    @JvmStatic
    external fun nativeSystem(reduceMotion: Boolean)

    @JvmStatic
    external fun nativeReturn()

    @JvmStatic
    external fun nativeBackgroundRun(context: Context, reason: String, deadlineMs: Long): String?
}

/** Operation name → implementation (BRIDGE.md "Operations"). */
internal object Ops {
    suspend fun dispatch(context: Context, op: String, a: JSONObject): JSONObject = when (op) {
        "app.info" -> AppBridge.info(context)
        "app.languages" -> AppBridge.languages()
        "app.set_language" -> L10n.set(context, a)
        "app.open_settings" -> AppBridge.openSettings(context)
        "app.open_url" -> AppBridge.openUrl(context, a)
        "app.share_text" -> AppBridge.shareText(context, a)
        "app.haptic" -> AppBridge.haptic(context, a)
        "app.status_bar" -> AppBridge.statusBar(a)
        // Rust shows and hides the keyboard itself through gpui-mobile; nothing to do here.
        "app.keyboard" -> JSONObject()
        // Back reaches gpui as the `escape` key; on «Сегодня» hz-ui sends the app to the background with this.
        "app.move_to_back" -> AppBridge.moveToBack()
        // «Сообщить о проблеме» (ADR-0006).
        "app.shake" -> ShakeBridge.setEnabled(context, a)
        "app.screenshot" -> ShakeBridge.screenshot(context, a)

        "auth.start" -> AuthBridge.start(a)

        "secure.get" -> SecureBridge.get(context, a)
        "secure.set" -> SecureBridge.set(context, a)
        "secure.delete" -> SecureBridge.delete(context, a)

        "photos.status" -> PhotosBridge.status(context)
        "photos.request" -> PhotosBridge.request(context)
        "photos.manage_limited" -> PhotosBridge.manageLimited(context)
        "photos.scan" -> PhotosBridge.scan(context, a)
        "photos.export" -> PhotosBridge.export(context, a)
        "photos.delete" -> PhotosBridge.delete(context, a)
        "photos.pick" -> PhotosBridge.pick(context, a)
        "camera.capture" -> PhotosBridge.capture(context)

        "health.status" -> HealthBridge.status(context)
        "health.request" -> HealthBridge.request(context, a)
        "health.write_meals" -> HealthBridge.writeMeals(context, a)
        "health.delete_meals" -> HealthBridge.deleteMeals(context, a)
        "health.write_water" -> HealthBridge.writeWater(context, a)
        "health.delete_water" -> HealthBridge.deleteWater(context, a)
        "health.read_weights" -> HealthBridge.readWeights(context, a)
        "health.read_workouts" -> HealthBridge.readWorkouts(context, a)
        "health.read_daily" -> HealthBridge.readDaily(context, a)
        "health.open" -> HealthBridge.open(context)
        // Debug builds only, not in BRIDGE.md's contract: the self-test's `health_meals` mode reads back what the
        // diary sync wrote.
        "health.read_meals" ->
            if (BuildConfig.DEBUG) HealthBridge.readOwnMeals(context, a)
            else throw BridgeError.unavailable(L10n.tr("Операция $op есть только в отладочной сборке", "Operation $op exists only in a debug build"))

        "notify.status" -> NotifyBridge.status(context)
        "notify.request" -> NotifyBridge.request(context)
        "notify.schedule" -> NotifyBridge.schedule(context, a)
        "notify.show" -> NotifyBridge.show(context, a)
        "notify.cancel_all" -> NotifyBridge.cancelAll(context)
        "notify.badge" -> JSONObject() // launchers show a dot by themselves

        "bg.schedule" -> BackgroundBridge.schedule(context, a)
        "bg.cancel" -> BackgroundBridge.cancel(context)

        "audio.start" -> AudioBridge.start(context)
        "audio.stop" -> AudioBridge.stop()
        "audio.cancel" -> AudioBridge.cancel()
        "audio.level" -> AudioBridge.level()

        else -> throw BridgeError.unavailable(L10n.tr("Операция $op не поддерживается на Android", "Operation $op isn't supported on Android"))
    }
}
