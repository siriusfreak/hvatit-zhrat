package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.Context
import android.graphics.Bitmap
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.Handler
import android.os.HandlerThread
import android.view.PixelCopy
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.util.UUID
import kotlin.coroutines.resume

/**
 * «Сообщить о проблеме» (ADR-0006 §5.2, §4.2): `app.shake` turns the accelerometer on while the app is in front
 * (registered in [MainActivity.onResume], removed in onPause, never in the background), a shake posts the `shake`
 * event; `app.screenshot` copies the window with PixelCopy (it sees the wgpu surface) into a JPEG in the cache.
 */
object ShakeBridge {
    @Volatile
    private var enabled = false
    private var listening: SensorManager? = null
    private val detector = ShakeDetector { NativeBridge.event(JSONObject().put("type", "shake")) }

    /** `app.shake {enabled}` → `{supported}`; no accelerometer: `unavailable`. */
    suspend fun setEnabled(context: Context, a: JSONObject): JSONObject {
        val sensors = context.getSystemService(SensorManager::class.java)
        if (sensors?.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) == null) {
            throw BridgeError.unavailable(L10n.tr("Нет акселерометра", "No accelerometer"))
        }
        enabled = a.optBoolean("enabled", false)
        withContext(Dispatchers.Main) {
            val activity = Foreground.current()
            if (enabled && activity is MainActivity) resume(activity) else pause()
        }
        return JSONObject().put("supported", true)
    }

    /** The Activity is in front: listen, when turned on. Main thread. */
    fun resume(activity: Activity) {
        if (!enabled || listening != null) return
        val sensors = activity.getSystemService(SensorManager::class.java) ?: return
        val sensor = sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) ?: return
        detector.reset()
        if (sensors.registerListener(detector, sensor, SensorManager.SENSOR_DELAY_UI)) listening = sensors
    }

    /** The Activity left the front: nothing listens. Main thread. */
    fun pause() {
        listening?.unregisterListener(detector)
        listening = null
    }

    /** `app.screenshot {max_edge, quality}` → `{path, width, height}`. */
    suspend fun screenshot(context: Context, a: JSONObject): JSONObject {
        val maxEdge = a.optInt("max_edge", 2048).coerceIn(256, 4096)
        val quality = (a.optDouble("quality", 0.8) * 100).toInt().coerceIn(30, 95)
        val activity = withContext(Dispatchers.Main) { Foreground.current() }
            ?: throw BridgeError.unavailable(L10n.tr("Нет окна для снимка", "No window to capture"))
        val view = activity.window.decorView
        val (w, h) = view.width to view.height
        if (w <= 0 || h <= 0) throw BridgeError.unavailable(L10n.tr("Окно пустое", "The window is empty"))
        val bitmap = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
        val thread = HandlerThread("hz-pixelcopy").apply { start() }
        val result = try {
            suspendCancellableCoroutine { cont ->
                PixelCopy.request(activity.window, bitmap, { code -> cont.resume(code) }, Handler(thread.looper))
            }
        } finally {
            thread.quitSafely()
        }
        if (result != PixelCopy.SUCCESS || blank(bitmap)) {
            bitmap.recycle()
            throw BridgeError.unavailable(L10n.tr("Снимок экрана не получился", "The screenshot came out empty"))
        }
        return withContext(Dispatchers.IO) {
            val scale = minOf(1f, maxEdge.toFloat() / maxOf(w, h))
            val out = if (scale < 1f) Bitmap.createScaledBitmap(bitmap, (w * scale).toInt(), (h * scale).toInt(), true) else bitmap
            val dir = File(context.cacheDir, "screenshots").apply { mkdirs() }
            val file = File(dir, "${UUID.randomUUID()}.jpg")
            file.outputStream().use { out.compress(Bitmap.CompressFormat.JPEG, quality, it) }
            val json = JSONObject().put("path", file.absolutePath).put("width", out.width).put("height", out.height)
            if (out !== bitmap) out.recycle()
            bitmap.recycle()
            json
        }
    }

    /** One colour on a sample grid: the surface was not copied. */
    private fun blank(b: Bitmap): Boolean {
        val first = b.getPixel(0, 0)
        for (y in 0 until 16) for (x in 0 until 8) {
            if (b.getPixel(x * (b.width - 1) / 7, y * (b.height - 1) / 15) != first) return false
        }
        return true
    }
}

/**
 * Square's seismic algorithm: a sample «accelerates» above 13 m/s²; a shake is a window of 0.5 s with at least
 * four samples over at least 0.25 s, three quarters of them accelerating; then 3 s of quiet.
 */
class ShakeDetector(private val clock: () -> Long = { System.nanoTime() }, private val onShake: () -> Unit) :
    SensorEventListener {

    private data class Sample(val t: Long, val accelerating: Boolean)

    private val samples = ArrayDeque<Sample>()
    private var quietUntil = 0L

    fun reset() {
        samples.clear()
        quietUntil = 0L
    }

    override fun onSensorChanged(event: SensorEvent) {
        val (x, y, z) = Triple(event.values[0], event.values[1], event.values[2])
        add(clock(), x * x + y * y + z * z > THRESHOLD * THRESHOLD)
    }

    /** One sample at `t` (ns); true when it completes a shake. */
    fun add(t: Long, accelerating: Boolean): Boolean {
        samples.addLast(Sample(t, accelerating))
        while (samples.size > 1 && t - samples.first().t > WINDOW_NS) samples.removeFirst()
        if (t < quietUntil) return false
        val span = t - samples.first().t
        val fast = samples.count { it.accelerating }
        if (samples.size >= 4 && span >= WINDOW_NS / 2 && fast * 4 >= samples.size * 3) {
            samples.clear()
            quietUntil = t + QUIET_NS
            // Sensor callbacks come on the main thread (registered without a Handler).
            onShake()
            return true
        }
        return false
    }

    override fun onAccuracyChanged(sensor: Sensor?, accuracy: Int) {}

    companion object {
        const val THRESHOLD = 13f
        const val WINDOW_NS = 500_000_000L
        const val QUIET_NS = 3_000_000_000L
    }
}
