package ru.siriusfrk.hvatit

/**
 * The URLs the app answers (AndroidManifest.xml intent filters): links of the import key from Telegram, the
 * in-app navigation scheme of notifications, and the Keycloak redirect. Pure string logic (JVM-tested).
 */
object Links {
    /** The app's own scheme (Keycloak redirect, `/link?code=…`), BRIDGE.md and hz_core::URL_SCHEME. */
    const val APP_SCHEME = "ru.siriusfrk.hvatit"

    /** The in-app navigation scheme of notification payloads (`hvatit://inbox`). */
    const val NAV_SCHEME = "hvatit"

    /** The public site: `https://hvatit.siriusfrk.me/link?code=…` (App Links once assetlinks.json is published). */
    const val HOST = "hvatit.siriusfrk.me"

    /** The path of the OAuth redirect `ru.siriusfrk.hvatit:/oauth2/callback?code=…&state=…`. */
    const val AUTH_PATH = "/oauth2/callback"

    enum class Kind { DEEPLINK, AUTH_REDIRECT, NONE }

    fun classify(url: String): Kind {
        val colon = url.indexOf(':')
        if (colon <= 0) return Kind.NONE
        val scheme = url.substring(0, colon).lowercase()
        val rest = url.substring(colon + 1)
        return when (scheme) {
            APP_SCHEME -> {
                // `ru.siriusfrk.hvatit:/oauth2/callback?…` (RFC 8252 private-use scheme, one slash) or with `//`.
                val path = rest.trimStart('/').substringBefore('?').substringBefore('#')
                if ("/$path" == AUTH_PATH || "/$path".startsWith("$AUTH_PATH/")) Kind.AUTH_REDIRECT else Kind.DEEPLINK
            }
            NAV_SCHEME -> Kind.DEEPLINK
            "https" -> {
                val host = rest.removePrefix("//").substringBefore('/').substringBefore('?').substringBefore('#')
                    .substringAfter('@').substringBefore(':').lowercase()
                if (host == HOST) Kind.DEEPLINK else Kind.NONE
            }
            else -> Kind.NONE
        }
    }

    /**
     * For logs: scheme, host and path without the query (an import key or an authorization code must not end up
     * in logcat).
     */
    fun redact(url: String): String {
        val cut = url.indexOfAny(charArrayOf('?', '#'))
        return if (cut < 0) url else url.substring(0, cut) + "?…"
    }
}
