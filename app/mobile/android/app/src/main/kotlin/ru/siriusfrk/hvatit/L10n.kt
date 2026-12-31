package ru.siriusfrk.hvatit

import android.content.Context
import android.content.res.Configuration
import android.os.LocaleList
import androidx.core.content.edit
import org.json.JSONObject
import java.util.Locale

/**
 * The language of the texts the native side writes itself (docs/app/ADR-0003-i18n.md): its error messages, which
 * Rust shows as they are, the notification channels and the «Записать все» action. Rust tells it the person's
 * choice with `app.set_language` (Settings «Язык / Language»); the choice is kept in preferences, so the next cold
 * start speaks it before Rust runs. «System» (and a build Rust never told) follows the device: ru* → Russian,
 * anything else → English, as the core does.
 */
object L10n {
    private const val PREFS = "hz_l10n"
    private const val KEY_CHOICE = "choice"
    private val CHOICES = setOf("system", "ru", "en")

    /** "system", "ru" or "en"; read once from preferences by [load]. */
    @Volatile
    private var choice: String = "system"

    /** App start ([App.onCreate]): the choice Rust gave last time. */
    fun load(context: Context) {
        choice = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY_CHOICE, null)
            ?.takeIf { it in CHOICES } ?: "system"
    }

    val isRussian: Boolean
        get() = when (choice) {
            "ru" -> true
            "en" -> false
            // The process's default is the first of the device's languages (or the app's own, Android 13+), as in
            // `app.languages`; it is also what a JVM unit test has.
            else -> Locale.getDefault().language.let { it.isEmpty() || it == "ru" }
        }

    /** One of two texts: `L10n.tr("Нет доступа к камере", "No access to the camera")`. */
    fun tr(ru: String, en: String): String = if (isRussian) ru else en

    /**
     * [context] speaking the app's language, for string resources (values-ru / values): the context itself when
     * the choice is «System».
     */
    fun localized(context: Context): Context {
        if (choice == "system") return context
        val config = Configuration(context.resources.configuration)
        config.setLocales(LocaleList(Locale.forLanguageTag(if (isRussian) "ru" else "en")))
        return context.createConfigurationContext(config)
    }

    fun string(context: Context, id: Int): String = localized(context).getString(id)

    /** `app.set_language {"choice", "locale"}`: kept for later; the notification channels are renamed at once. */
    fun set(context: Context, a: JSONObject): JSONObject {
        val next = a.optString("choice").ifEmpty { a.optString("locale") }.ifEmpty { "system" }
        if (next !in CHOICES) throw BridgeError.invalidArgs(tr("Неизвестный язык: $next", "Unknown language: $next"))
        val before = isRussian
        choice = next
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit { putString(KEY_CHOICE, next) }
        // createNotificationChannels with the same ids only renames them: the person's settings stay.
        if (isRussian != before) NotifyBridge.createChannels(context)
        return JSONObject()
    }
}
