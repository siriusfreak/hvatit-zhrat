package ru.siriusfrk.hvatit

import org.json.JSONArray
import org.json.JSONObject

/**
 * A failed bridge operation. [code] is one of BRIDGE.md's codes; [message] is human text in the app's language
 * ([L10n.tr]: the UI may show it as is).
 */
class BridgeError(val code: String, message: String) : Exception(message) {
    init {
        require(code in CODES) { "unknown bridge error code $code" }
    }

    companion object {
        val CODES = setOf("unavailable", "denied", "cancelled", "not_found", "invalid_args", "internal")

        fun unavailable(message: String) = BridgeError("unavailable", message)
        fun denied(message: String) = BridgeError("denied", message)
        fun cancelled(message: String = L10n.tr("Отменено", "Cancelled")) = BridgeError("cancelled", message)
        fun notFound(message: String) = BridgeError("not_found", message)
        fun invalidArgs(message: String) = BridgeError("invalid_args", message)
        fun internal(message: String) = BridgeError("internal", message)
    }
}

/** JSON helpers shared by the bridges (org.json: part of the platform, no extra dependency). */
object BridgeJson {
    /** `{"error": {"code": …, "message": …}}`: the failure shape of every operation. */
    fun error(code: String, message: String): JSONObject =
        JSONObject().put("error", JSONObject().put("code", code).put("message", message))

    /** Maps anything thrown by an operation to the error shape; never throws itself. */
    fun fromThrowable(t: Throwable): JSONObject = when (t) {
        is BridgeError -> error(t.code, t.message ?: t.code)
        is SecurityException -> error("denied", t.message ?: L10n.tr("Нет разрешения", "No permission"))
        is org.json.JSONException -> error("invalid_args", t.message ?: L10n.tr("Неверные аргументы", "Invalid arguments"))
        is IllegalArgumentException -> error("invalid_args", t.message ?: L10n.tr("Неверные аргументы", "Invalid arguments"))
        else -> error("internal", "${t.javaClass.simpleName}: ${t.message ?: L10n.tr("без описания", "no description")}")
    }

    /** Parses the arguments of a call: an empty string is `{}`. */
    fun args(json: String): JSONObject = if (json.isBlank()) JSONObject() else JSONObject(json)

    fun JSONObject.requireString(key: String): String {
        if (!has(key) || isNull(key)) throw BridgeError.invalidArgs(L10n.tr("Нет аргумента «$key»", "Missing argument “$key”"))
        return getString(key)
    }

    fun JSONObject.optLongOrNull(key: String): Long? = if (has(key) && !isNull(key)) getLong(key) else null

    fun JSONArray.strings(): List<String> = List(length()) { getString(it) }

    fun JSONArray.objects(): List<JSONObject> = List(length()) { getJSONObject(it) }

    fun List<String>.toJsonArray(): JSONArray = JSONArray().also { a -> forEach { a.put(it) } }
}

/** Process-wide scope for work that outlives a call (share imports, debounced events). */
object AppScope : kotlinx.coroutines.CoroutineScope by kotlinx.coroutines.CoroutineScope(
    kotlinx.coroutines.SupervisorJob() + kotlinx.coroutines.Dispatchers.IO +
        kotlinx.coroutines.CoroutineExceptionHandler { _, t -> android.util.Log.e("hvatit", "background task failed", t) },
)
