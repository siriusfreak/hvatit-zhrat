package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Color
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import android.system.ErrnoException
import android.system.Os
import android.util.Log
import android.view.View
import android.view.WindowManager
import androidx.annotation.Keep
import androidx.core.content.IntentCompat
import androidx.core.net.toUri
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import dev.gpui.mobile.GpuiActivity
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject

/**
 * The app's only screen: gpui-mobile's NativeActivity (the Rust UI draws the whole window) plus the routing of
 * everything that arrives as an Intent: deep links, images shared into the app, notification taps, the debug
 * self-test. Each becomes an event of BRIDGE.md for Rust.
 */
class MainActivity : GpuiActivity() {
    private var photosObserver: AutoCloseable? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        // A re-created Activity (process death) or one opened from Recents must not replay the old Intent.
        val fromHistory = intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0
        val fresh = savedInstanceState == null && !fromHistory
        // Before super.onCreate starts the native side: the environment is never changed under running Rust threads.
        if (fresh) E2eLogin.adopt(intent)
        super.onCreate(savedInstanceState)
        SystemBars.setUp(this)
        if (fresh) IntentRouter.route(this, intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        E2eLogin.refuseLate(intent)
        IntentRouter.route(this, intent)
    }

    override fun onStart() {
        super.onStart()
        NativeBridge.event(JSONObject().put("type", "lifecycle").put("state", "foreground"))
        photosObserver = LibraryScanner.observeChanges(applicationContext) {
            NativeBridge.event(JSONObject().put("type", "photos_changed"))
        }
    }

    override fun onStop() {
        photosObserver?.close()
        photosObserver = null
        NativeBridge.event(JSONObject().put("type", "lifecycle").put("state", "background"))
        super.onStop()
    }

    override fun onResume() {
        super.onResume()
        // «Remove animations» and the developer option set it to 0; changed only outside the app.
        val scale = Settings.Global.getFloat(contentResolver, Settings.Global.ANIMATOR_DURATION_SCALE, 1f)
        NativeBridge.system(reduceMotion = scale == 0f)
        ShakeBridge.resume(this)
    }

    override fun onPause() {
        ShakeBridge.pause()
        super.onPause()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        // gpui-mobile can miss telling gpui that its window is active again (crates/hz-mobile/src/android/active.rs).
        if (hasFocus) NativeBridge.windowFocused()
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        SystemBars.applyAppearance(this)
    }

    /**
     * gpui-mobile asks the host before opening a URL (`cx.open_url`, its url_launcher): web pages open in a Custom
     * Tab over the app, everything else goes to the system. Called from the GPUI thread.
     */
    @Keep
    @Suppress("unused")
    fun gpuiOpenUrl(url: String): Boolean {
        val scheme = url.substringBefore(':').lowercase()
        if (scheme != "https" && scheme != "http") return false
        val uri = url.toUri()
        runOnUiThread {
            if (!AppBridge.openInCustomTab(this, uri)) AppBridge.openExternal(this, uri)
        }
        return true
    }
}

/**
 * Debug builds: the test account of an automated run, `am start -S -n ru.siriusfrk.hvatit/.MainActivity
 * --es HZ_E2E_USER … --es HZ_E2E_PASS …`, goes into the process environment, where the Rust login of an e2e build
 * (hz-core's `e2e_login`, `build-android.sh --e2e`) reads it and submits Keycloak's form instead of opening the
 * Custom Tab. Taken only at a fresh start, before the native side runs ([MainActivity.onCreate]); the extras are
 * removed from the Intent and the values never reach a log line. Any app may start this exported Activity, which
 * is why release builds ignore the extras (and their library has no form login at all).
 */
internal object E2eLogin {
    private const val TAG = "hvatit"
    const val USER = "HZ_E2E_USER"
    const val PASS = "HZ_E2E_PASS"

    fun adopt(intent: Intent?) {
        if (intent == null || !(intent.hasExtra(USER) || intent.hasExtra(PASS))) return
        val user = intent.getStringExtra(USER)
        val pass = intent.getStringExtra(PASS)
        intent.removeExtra(USER)
        intent.removeExtra(PASS)
        when {
            !BuildConfig.DEBUG -> Log.w(TAG, "e2e login is available in debug builds only")
            user.isNullOrEmpty() || pass.isNullOrEmpty() -> Log.w(TAG, "e2e login needs both $USER and $PASS")
            else -> try {
                Os.setenv(USER, user, true)
                Os.setenv(PASS, pass, true)
                Log.i(TAG, "e2e: the test account signs in at the next login")
            } catch (e: ErrnoException) {
                Log.w(TAG, "e2e login not armed (errno ${e.errno})")
            }
        }
    }

    /** The app runs already: its native threads read the environment, which is not changed under them. */
    fun refuseLate(intent: Intent) {
        if (!(intent.hasExtra(USER) || intent.hasExtra(PASS))) return
        intent.removeExtra(USER)
        intent.removeExtra(PASS)
        Log.w(TAG, "e2e login ignored: the app runs already (start it afresh with am start -S)")
    }
}

/** Intent → BRIDGE.md event. */
internal object IntentRouter {
    private const val TAG = "hvatit"
    private const val EXTRA_SELFTEST = "hz_selftest"
    private const val EXTRA_SELFTEST_MODE = "hz_selftest_mode"
    private const val MAX_SHARED_IMAGES = 20

    fun route(activity: Activity, intent: Intent) {
        // A notification tap (content PendingIntent of NotificationReceiver).
        intent.getStringExtra(NotifyBridge.EXTRA_ID)?.let { id ->
            val payload = intent.getStringExtra(NotifyBridge.EXTRA_PAYLOAD) ?: ""
            intent.removeExtra(NotifyBridge.EXTRA_ID)
            NativeBridge.event(
                JSONObject().put("type", "notification").put("id", id).put("payload", payload).put("action", "open"),
            )
        }
        // `adb shell am start -n ru.siriusfrk.hvatit/.MainActivity --ez hz_selftest true`, or with
        // `--es hz_selftest_mode health|auth|pick|camera|audio|system` for the steps that need a person (or
        // uiautomator) at the screen, `scan|health_read` for the checks over time, `health_meals` for what the sync
        // wrote into Health Connect (selftest.rs). Debug builds only: any app may start this exported Activity, and
        // the self-test replaces the reminder schedule.
        val mode = intent.getStringExtra(EXTRA_SELFTEST_MODE)
        if (intent.getBooleanExtra(EXTRA_SELFTEST, false) || mode != null) {
            intent.removeExtra(EXTRA_SELFTEST)
            intent.removeExtra(EXTRA_SELFTEST_MODE)
            if (BuildConfig.DEBUG) {
                NativeBridge.event(JSONObject().put("type", "selftest").put("mode", mode ?: "basic"))
            } else {
                Log.w(TAG, "self-test is available in debug builds only")
            }
        }
        when (intent.action) {
            Intent.ACTION_VIEW -> intent.dataString?.let { url -> routeUrl(url) }
            Intent.ACTION_SEND, Intent.ACTION_SEND_MULTIPLE -> routeShare(activity, intent)
        }
    }

    private fun routeUrl(url: String) {
        when (Links.classify(url)) {
            Links.Kind.DEEPLINK -> {
                Log.i(TAG, "deep link ${Links.redact(url)}")
                NativeBridge.event(JSONObject().put("type", "deeplink").put("url", url))
            }
            // Normally AuthRedirectActivity takes these; handled the same way if one lands here.
            Links.Kind.AUTH_REDIRECT -> AuthBridge.onRedirect(url)
            Links.Kind.NONE -> Log.w(TAG, "ignored link ${Links.redact(url)}")
        }
    }

    /** Images shared into the app: copied into the cache as JPEG ≤ 2048 px while the read grant lasts. */
    private fun routeShare(activity: Activity, intent: Intent) {
        val type = intent.type ?: ""
        if (!type.startsWith("image/")) {
            Log.w(TAG, "share of $type ignored: only images")
            return
        }
        val context = activity.applicationContext
        val own = ShareSources.ownAuthorities(context)
        val (uris, refused) = sharedUris(intent).distinct().partition { ShareSources.accepts(it.scheme, it.authority, own) }
        if (refused.isNotEmpty()) Log.w(TAG, "share: ${refused.size} URI(s) refused (not another app's content)")
        if (uris.isEmpty()) return
        AppScope.launch {
            val paths = JSONArray()
            for (uri in uris.take(MAX_SHARED_IMAGES)) {
                try {
                    paths.put(Images.importJpeg(context, uri, "share", Images.DEFAULT_MAX_EDGE, Images.DEFAULT_QUALITY).path)
                } catch (e: Exception) {
                    Log.w(TAG, "shared image not readable", e)
                }
            }
            if (paths.length() > 0) NativeBridge.event(JSONObject().put("type", "share").put("paths", paths))
        }
    }

    private fun sharedUris(intent: Intent): List<Uri> {
        val out = mutableListOf<Uri>()
        if (intent.action == Intent.ACTION_SEND_MULTIPLE) {
            IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let { out += it }
        } else {
            IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)?.let { out += it }
        }
        intent.clipData?.let { clip -> for (i in 0 until clip.itemCount) clip.getItemAt(i).uri?.let { out += it } }
        return out
    }
}

/** Which URIs shared into the app it reads ([accepts] is pure: JVM-tested). */
internal object ShareSources {
    /**
     * Only `content://` URIs of another app's provider: the sender's read grant is what makes them readable. A
     * `file://` URI, or a `content://` one of the app's own providers, would be read with the app's own rights (its
     * private files; the photo library in the `auto` flavor) on behalf of a sender that has none of them.
     */
    fun accepts(scheme: String?, authority: String?, own: Set<String>): Boolean {
        if (scheme?.lowercase() != "content") return false
        // `<user id>@<authority>` names the same provider as `<authority>`.
        val name = authority?.substringAfterLast('@')?.trim()?.lowercase()
        return !name.isNullOrEmpty() && name !in own
    }

    /** The authorities of every provider in the app's manifest (merged: the FileProvider, androidx's, ML Kit's). */
    fun ownAuthorities(context: Context): Set<String> {
        val pm = context.packageManager
        val flags = PackageManager.GET_PROVIDERS or PackageManager.MATCH_DISABLED_COMPONENTS
        val providers = try {
            if (Build.VERSION.SDK_INT >= 33) {
                pm.getPackageInfo(context.packageName, PackageManager.PackageInfoFlags.of(flags.toLong())).providers
            } else {
                @Suppress("DEPRECATION")
                pm.getPackageInfo(context.packageName, flags).providers
            }
        } catch (e: PackageManager.NameNotFoundException) {
            null
        }
        val names = providers.orEmpty().flatMap { it.authority.orEmpty().split(';') } + "${context.packageName}.files"
        return names.map { it.trim().lowercase() }.filter { it.isNotEmpty() }.toSet()
    }
}

/**
 * Edge to edge on every API level (targetSdk 36 forces it from Android 15 on). The Rust UI draws the whole window;
 * the system bars, the display cutout and the keyboard become padding of the content view (NativeActivity's content
 * rect is the free part of the screen) and go to Rust as the safe-area insets hz-ui lays out with
 * ([NativeBridge.insets]).
 */
internal object SystemBars {
    fun setUp(activity: Activity) {
        val window = activity.window
        WindowCompat.setDecorFitsSystemWindows(window, false)
        @Suppress("DEPRECATION")
        if (Build.VERSION.SDK_INT < 35) {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
        }
        if (Build.VERSION.SDK_INT >= 29) {
            window.isNavigationBarContrastEnforced = false
            // Deprecated (no effect) from API 35, where the status bar is always transparent.
            @Suppress("DEPRECATION")
            window.isStatusBarContrastEnforced = false
        }
        if (Build.VERSION.SDK_INT >= 28) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        val content = activity.findViewById<View>(android.R.id.content)
        ViewCompat.setOnApplyWindowInsetsListener(content) { view, insets ->
            val bars = insets.getInsets(WindowInsetsCompat.Type.systemBars() or WindowInsetsCompat.Type.displayCutout())
            val ime = insets.getInsets(WindowInsetsCompat.Type.ime())
            val bottom = maxOf(bars.bottom, ime.bottom)
            view.setPadding(bars.left, bars.top, bars.right, bottom)
            // gpui's window still covers everything: the screens keep their content inside these.
            NativeBridge.insets(bars.left, bars.top, bars.right, bottom)
            WindowInsetsCompat.CONSUMED
        }
        ViewCompat.requestApplyInsets(content)
        applyAppearance(activity)
    }

    /** What the page under the clock asks for (`app.status_bar`); null until the first one is drawn. */
    private var light: Boolean? = null

    /** Main thread. */
    fun setLight(activity: Activity?, light: Boolean) {
        this.light = light
        if (activity != null) applyAppearance(activity)
    }

    /** Dark status and navigation bar icons on light pages, light ones on dark pages; by the system's theme at first. */
    fun applyAppearance(activity: Activity) {
        val night = activity.resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK ==
            Configuration.UI_MODE_NIGHT_YES
        WindowCompat.getInsetsController(activity.window, activity.window.decorView).apply {
            isAppearanceLightStatusBars = !(light ?: night)
            isAppearanceLightNavigationBars = !night
        }
    }
}
