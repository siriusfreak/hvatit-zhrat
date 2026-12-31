package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Context
import android.content.Intent
import android.content.IntentSender
import android.content.pm.PackageManager
import android.os.Bundle
import android.util.Log
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.MainScope
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong

/**
 * A transparent Activity for the things a NativeActivity cannot do itself: runtime permission prompts and
 * `startActivityForResult` (Photo Picker, camera, the Health Connect permission screen). The suspending caller
 * registers a request, the Activity runs it and finishes, the caller resumes with the outcome.
 *
 * Content URIs in a result (the Photo Picker's) are readable only while the Activity that received them lives: a
 * `hold` request keeps the proxy until the caller has copied them and calls [Outcome.release].
 *
 * After a process death the request is gone with its caller: a re-created proxy just finishes.
 */
class ProxyActivity : Activity() {
    private var request: Request? = null
    private val scope = MainScope()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val req = pending[intent.getLongExtra(EXTRA_ID, -1)]
        if (req == null) {
            finish()
            return
        }
        request = req
        req.started.complete(Unit)
        // Re-created after a configuration change: the request is already in flight and answers this instance.
        if (savedInstanceState != null) return
        try {
            when (req) {
                is Request.Permissions -> requestPermissions(req.permissions, REQUEST_CODE)
                is Request.ForResult -> startActivityForResult(req.build(this), REQUEST_CODE)
                // A system confirmation (MediaStore.createTrashRequest): its result comes to onActivityResult.
                is Request.ForSender -> startIntentSenderForResult(req.sender, REQUEST_CODE, null, 0, 0, 0)
            }
        } catch (e: ActivityNotFoundException) {
            req.outcome.completeExceptionally(BridgeError.unavailable(L10n.tr("На телефоне нет приложения для этого", "There's no app on the phone for this")))
            finish()
        } catch (e: Exception) {
            Log.w(TAG, "proxy request failed", e)
            req.outcome.completeExceptionally(e)
            finish()
        }
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        val req = request ?: return finish()
        // An interrupted request comes back empty: report the current state instead.
        val grants = req.let { it as? Request.Permissions }?.permissions?.associateWith { p ->
            val i = permissions.indexOf(p)
            if (i >= 0 && i < grantResults.size) grantResults[i] == PackageManager.PERMISSION_GRANTED
            else ContextCompat.checkSelfPermission(this, p) == PackageManager.PERMISSION_GRANTED
        } ?: emptyMap()
        req.outcome.complete(Outcome(RESULT_OK, null, grants))
        finish()
    }

    @Deprecated("startActivityForResult is the only way for a plain Activity")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        val req = request ?: return finish()
        val hold = req is Request.ForResult && req.hold && resultCode == RESULT_OK
        req.outcome.complete(Outcome(resultCode, data, emptyMap()) { req.released.complete(Unit) })
        if (!hold) {
            finish()
            return
        }
        // Keep the result's URI grants alive until the caller is done with them (bounded: never stuck on screen).
        scope.launch {
            withTimeoutOrNull(HOLD_TIMEOUT_MS) { req.released.await() }
            finish()
        }
    }

    override fun onDestroy() {
        // Finished without an answer (the system killed the prompt, Back on a blank proxy): cancelled.
        if (isFinishing) request?.outcome?.complete(Outcome(RESULT_CANCELED, null, emptyMap()))
        scope.cancel()
        super.onDestroy()
    }

    /** What the proxy brings back. [release] lets a held proxy finish (a no-op otherwise). */
    class Outcome(
        val resultCode: Int,
        val data: Intent?,
        val grants: Map<String, Boolean>,
        private val onRelease: () -> Unit = {},
    ) {
        fun release() = onRelease()
    }

    sealed class Request {
        val started = CompletableDeferred<Unit>()
        val outcome = CompletableDeferred<Outcome>()
        val released = CompletableDeferred<Unit>()

        class Permissions(val permissions: Array<String>) : Request()

        /** [build] makes the Intent on the proxy's own Context (contracts need one). */
        class ForResult(val build: (Context) -> Intent, val hold: Boolean) : Request()

        /** A PendingIntent's sender: a system dialog such as MediaStore's trash request. */
        class ForSender(val sender: IntentSender) : Request()
    }

    companion object {
        private const val TAG = "hvatit"
        private const val EXTRA_ID = "ru.siriusfrk.hvatit.proxy.id"
        private const val REQUEST_CODE = 7401
        private val pending = ConcurrentHashMap<Long, Request>()
        private val ids = AtomicLong(1)

        /**
         * Asks for [permissions]; returns permission → granted. Granted ones are not asked again unless [always]
         * (Android 14's "select more photos" prompt is the same request repeated).
         */
        suspend fun requestPermissions(
            context: Context,
            permissions: Array<String>,
            always: Boolean = false,
        ): Map<String, Boolean> {
            val missing = permissions.filter {
                ContextCompat.checkSelfPermission(context, it) != PackageManager.PERMISSION_GRANTED
            }
            if (missing.isEmpty() && !always) return permissions.associateWith { true }
            val outcome = launch(Request.Permissions(if (always) permissions else missing.toTypedArray()))
            return permissions.associateWith { p ->
                outcome.grants[p] ?: (ContextCompat.checkSelfPermission(context, p) == PackageManager.PERMISSION_GRANTED)
            }
        }

        /**
         * `startActivityForResult` of the Intent [build] makes; returns the result code and data. With [hold] the
         * proxy (and the URI grants of its result) stays until [Outcome.release].
         */
        suspend fun startForResult(hold: Boolean = false, build: (Context) -> Intent): Outcome =
            launch(Request.ForResult(build, hold))

        /** `startIntentSenderForResult` of [sender] (a system confirmation); returns its result code. */
        suspend fun startForSender(sender: IntentSender): Outcome = launch(Request.ForSender(sender))

        private suspend fun launch(req: Request): Outcome {
            val id = ids.getAndIncrement()
            pending[id] = req
            try {
                withContext(Dispatchers.Main) {
                    val host = Foreground.current()
                        ?: throw BridgeError.unavailable(L10n.tr("Откройте приложение: запрос можно показать только на экране", "Open the app: the request can only be shown on screen"))
                    // No transition: the theme (HzProxy) is translucent without window animations.
                    host.startActivity(Intent(host, ProxyActivity::class.java).putExtra(EXTRA_ID, id))
                }
                // Android may refuse to start it (the app went to the background a moment ago).
                withTimeoutOrNull(START_TIMEOUT_MS) { req.started.await() }
                    ?: throw BridgeError.unavailable(L10n.tr("Окно запроса не открылось: откройте приложение и попробуйте ещё раз", "The request window didn't open: open the app and try again"))
                return req.outcome.await()
            } finally {
                pending.remove(id)
            }
        }

        private const val START_TIMEOUT_MS = 10_000L
        private const val HOLD_TIMEOUT_MS = 60_000L
    }
}
