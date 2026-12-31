package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.LocaleList
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager
import android.provider.Settings
import android.view.HapticFeedbackConstants
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.content.edit
import androidx.core.net.toUri
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.requireString
import java.io.File
import java.util.Locale
import java.util.TimeZone
import java.util.UUID

/** `app.*`: system services that are not a feature of their own. The keyboard is Rust's (gpui-mobile). */
object AppBridge {
    private const val PREFS = "hvatit_app"
    private const val KEY_INSTALLATION = "installation_id"

    fun info(context: Context): JSONObject {
        val pm = context.packageManager
        val pkg = if (Build.VERSION.SDK_INT >= 33) {
            pm.getPackageInfo(context.packageName, android.content.pm.PackageManager.PackageInfoFlags.of(0))
        } else {
            @Suppress("DEPRECATION")
            pm.getPackageInfo(context.packageName, 0)
        }
        val build = if (Build.VERSION.SDK_INT >= 28) pkg.longVersionCode else @Suppress("DEPRECATION") pkg.versionCode.toLong()
        val dataDir = File(context.filesDir, "hz").apply { mkdirs() }
        val locale = Locale.getDefault()
        return JSONObject()
            .put("platform", "android")
            .put("os_version", Build.VERSION.RELEASE ?: Build.VERSION.SDK_INT.toString())
            .put("app_version", pkg.versionName ?: BuildConfig.VERSION_NAME)
            .put("build", build.toString())
            .put("device_model", deviceModel())
            .put("flavor", BuildConfig.FLAVOR)
            .put("locale", if (locale.country.isEmpty()) locale.language else "${locale.language}_${locale.country}")
            .put("timezone", TimeZone.getDefault().id)
            .put("data_dir", dataDir.absolutePath)
            .put("cache_dir", context.cacheDir.absolutePath)
            .put("installation_id", installationId(context))
    }

    /**
     * `app.languages`: the person's preferred languages in order ("en-US", "ru-RU"): the system list, or the app's
     * own language when one is set for it (Android 13 per-app languages change the default list of this process).
     */
    fun languages(): JSONObject {
        val list = LocaleList.getDefault()
        val tags = org.json.JSONArray()
        for (i in 0 until list.size()) tags.put(list.get(i).toLanguageTag())
        return JSONObject().put("languages", tags)
    }

    /** "Google Pixel 8": the model, prefixed with the maker unless the model already says it. */
    fun deviceModel(manufacturer: String = Build.MANUFACTURER ?: "", model: String = Build.MODEL ?: ""): String {
        val maker = manufacturer.replaceFirstChar { it.titlecase(Locale.ROOT) }
        return when {
            model.isEmpty() -> maker
            maker.isEmpty() || model.startsWith(manufacturer, ignoreCase = true) -> model
            else -> "$maker $model"
        }
    }

    /** One random id per installation (device registration on the server); excluded from backups. */
    @Synchronized
    fun installationId(context: Context): String {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        prefs.getString(KEY_INSTALLATION, null)?.let { return it }
        val id = UUID.randomUUID().toString()
        prefs.edit(commit = true) { putString(KEY_INSTALLATION, id) }
        return id
    }

    suspend fun openSettings(context: Context): JSONObject {
        val intent = Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
        start(context, intent)
        return JSONObject()
    }

    suspend fun openUrl(context: Context, a: JSONObject): JSONObject {
        val uri = a.requireString("url").toUri()
        if (uri.scheme.isNullOrEmpty()) throw BridgeError.invalidArgs(L10n.tr("Нет схемы в адресе", "The address has no scheme"))
        val opened = withContext(Dispatchers.Main) {
            val host = Foreground.current()
            val web = uri.scheme == "https" || uri.scheme == "http"
            (web && host != null && openInCustomTab(host, uri)) || openExternal(host ?: context, uri)
        }
        return JSONObject().put("opened", opened)
    }

    suspend fun shareText(context: Context, a: JSONObject): JSONObject {
        val text = a.requireString("text")
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text)
        start(context, Intent.createChooser(send, L10n.string(context, R.string.share_title)))
        return JSONObject()
    }

    suspend fun haptic(context: Context, a: JSONObject): JSONObject {
        val kind = a.optString("kind", "light")
        withContext(Dispatchers.Main) {
            val view = Foreground.current()?.window?.decorView
            if (view == null || !view.performHapticFeedback(hapticConstant(kind))) vibrate(context, kind)
        }
        return JSONObject()
    }

    /** Light clock and battery over a photo or the app's own dark theme, which need not be the system's. */
    suspend fun statusBar(a: JSONObject): JSONObject {
        val light = a.optBoolean("light", false)
        withContext(Dispatchers.Main) { SystemBars.setLight(Foreground.current(), light) }
        return JSONObject()
    }

    private fun hapticConstant(kind: String): Int = when (kind) {
        "success" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY
        "warning" -> HapticFeedbackConstants.LONG_PRESS
        "error" -> if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS
        "medium" -> HapticFeedbackConstants.VIRTUAL_KEY
        "selection" -> HapticFeedbackConstants.CLOCK_TICK
        else -> HapticFeedbackConstants.KEYBOARD_TAP // light
    }

    private fun vibrate(context: Context, kind: String) {
        val vibrator = if (Build.VERSION.SDK_INT >= 31) {
            context.getSystemService(VibratorManager::class.java)?.defaultVibrator
        } else {
            @Suppress("DEPRECATION")
            context.getSystemService(Context.VIBRATOR_SERVICE) as? Vibrator
        } ?: return
        if (!vibrator.hasVibrator()) return
        val effect = if (Build.VERSION.SDK_INT >= 29) {
            when (kind) {
                "medium", "warning" -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_HEAVY_CLICK)
                "success", "error" -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_DOUBLE_CLICK)
                "selection" -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_TICK)
                else -> VibrationEffect.createPredefined(VibrationEffect.EFFECT_CLICK)
            }
        } else {
            VibrationEffect.createOneShot(if (kind == "light" || kind == "selection") 10 else 25, VibrationEffect.DEFAULT_AMPLITUDE)
        }
        vibrator.vibrate(effect)
    }

    /** Back on the root screen: the app goes to the background like any Android app (the Activity stays). */
    suspend fun moveToBack(): JSONObject {
        withContext(Dispatchers.Main) { Foreground.current()?.moveTaskToBack(true) }
        return JSONObject()
    }

    /** A Custom Tab over [activity]; false when no browser can show one. */
    fun openInCustomTab(activity: Activity, uri: Uri): Boolean = try {
        CustomTabsIntent.Builder().setShowTitle(true).build().launchUrl(activity, uri)
        true
    } catch (e: ActivityNotFoundException) {
        false
    }

    /** The app the system picks for [uri]; false when there is none. */
    fun openExternal(context: Context, uri: Uri): Boolean = try {
        val intent = Intent(Intent.ACTION_VIEW, uri)
        if (context !is Activity) intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        context.startActivity(intent)
        true
    } catch (e: ActivityNotFoundException) {
        false
    }

    /** Starts [intent] from the screen we are on (or as a new task when the app is in the background). */
    private suspend fun start(context: Context, intent: Intent) = withContext(Dispatchers.Main) {
        val host = Foreground.current()
        try {
            if (host != null) host.startActivity(intent) else context.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (e: ActivityNotFoundException) {
            throw BridgeError.unavailable(L10n.tr("На телефоне нет приложения для этого", "There's no app on the phone for this"))
        }
    }
}
