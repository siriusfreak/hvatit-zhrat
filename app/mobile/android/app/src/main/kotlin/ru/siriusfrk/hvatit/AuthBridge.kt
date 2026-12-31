package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.browser.customtabs.CustomTabsIntent
import androidx.core.net.toUri
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.requireString

/**
 * `auth.start`: the Keycloak page in a Custom Tab (the browser's own cookies: an existing Keycloak session signs in
 * with one tap). The redirect `ru.siriusfrk.hvatit:/oauth2/callback?code=…` arrives at [AuthRedirectActivity],
 * which completes the pending call. Closing the tab without signing in brings [MainActivity] back without a
 * redirect: that is `cancelled`. A redirect with no pending call (the process was killed while the tab was open)
 * becomes an `auth_redirect` event.
 */
object AuthBridge {
    private const val TAG = "hvatit"

    /** How long [MainActivity] must stay resumed without a redirect before the login counts as cancelled. */
    private const val CANCEL_GRACE_MS = 700L

    private val main = Handler(Looper.getMainLooper())
    private val lock = Any()
    private var pending: CompletableDeferred<String>? = null

    /** The browser has covered the app since the pending call started. */
    private var leftApp = false

    suspend fun start(a: JSONObject): JSONObject {
        val url = a.requireString("url")
        val uri = url.toUri()
        if (uri.scheme != "https") throw BridgeError.invalidArgs(L10n.tr("Адрес входа должен быть https", "The sign-in address must be https"))
        val ephemeral = a.optBoolean("ephemeral", false)
        val result = CompletableDeferred<String>()
        synchronized(lock) {
            pending?.completeExceptionally(BridgeError.cancelled(L10n.tr("Вход начат заново", "Sign-in started over")))
            pending = result
            leftApp = false
        }
        try {
            withContext(Dispatchers.Main) {
                val host = Foreground.current() ?: throw BridgeError.unavailable(L10n.tr("Откройте приложение, чтобы войти", "Open the app to sign in"))
                launch(host, uri, ephemeral)
            }
            return JSONObject().put("redirect_url", result.await())
        } finally {
            synchronized(lock) { if (pending === result) pending = null }
        }
    }

    private fun launch(host: Activity, uri: Uri, ephemeral: Boolean) {
        val tab = CustomTabsIntent.Builder()
            .setShowTitle(true)
            .setUrlBarHidingEnabled(false)
            .setShareState(CustomTabsIntent.SHARE_STATE_OFF)
            .setDownloadButtonEnabled(false)
            .setBookmarksButtonEnabled(false)
            .build()
        // A private session is a hint: browsers without support show a normal tab.
        if (ephemeral) tab.intent.putExtra(EXTRA_EPHEMERAL_BROWSING, true)
        try {
            tab.launchUrl(host, uri)
        } catch (e: ActivityNotFoundException) {
            throw BridgeError.unavailable(L10n.tr("На телефоне нет браузера для входа", "There's no browser on the phone to sign in with"))
        }
    }

    /** From [AuthRedirectActivity] (and [IntentRouter]): completes the pending call or becomes an event. */
    fun onRedirect(url: String) {
        val p = synchronized(lock) { pending.also { pending = null } }
        if (p != null && p.complete(url)) {
            Log.i(TAG, "auth redirect delivered to the pending login")
            return
        }
        Log.i(TAG, "auth redirect without a pending login: event")
        NativeBridge.event(JSONObject().put("type", "auth_redirect").put("url", url))
    }

    fun onMainPaused() {
        synchronized(lock) { if (pending != null) leftApp = true }
    }

    /** Back in the app with the login still pending: the tab was closed without signing in. */
    fun onMainResumed() {
        val p = synchronized(lock) { if (leftApp) pending else null } ?: return
        main.postDelayed({
            val cancel = synchronized(lock) {
                (pending === p && leftApp).also { if (it) pending = null }
            }
            if (cancel) p.completeExceptionally(BridgeError.cancelled(L10n.tr("Вход отменён", "Sign-in cancelled")))
        }, CANCEL_GRACE_MS)
    }

    /** androidx.browser's `CustomTabsIntent.EXTRA_ENABLE_EPHEMERAL_BROWSING` (an experimental API in 1.9+). */
    private const val EXTRA_EPHEMERAL_BROWSING = "androidx.browser.customtabs.extra.ENABLE_EPHEMERAL_BROWSING"
}

/**
 * Receives `ru.siriusfrk.hvatit:/oauth2/callback?…` from the browser, hands it to [AuthBridge] and brings the app
 * back over the Custom Tab (MainActivity is singleTask: starting it clears what lies above it).
 */
class AuthRedirectActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (savedInstanceState == null) intent?.dataString?.let { AuthBridge.onRedirect(it) }
        startActivity(
            Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP or Intent.FLAG_ACTIVITY_SINGLE_TOP),
        )
        finish()
    }
}
