package ru.siriusfrk.hvatit

import android.Manifest
import android.content.Context
import android.media.MediaRecorder
import android.os.Build
import android.os.SystemClock
import android.util.Log
import org.json.JSONObject
import java.io.File
import kotlin.math.log10

/** `audio.*`: voice input as AAC in an MPEG-4 container (`.m4a`); the server transcribes it with whisper. */
object AudioBridge {
    private const val TAG = "hvatit"
    private const val SAMPLE_RATE = 44_100
    private const val BIT_RATE = 64_000

    private val lock = Any()
    private var recorder: MediaRecorder? = null
    private var file: File? = null
    private var startedAt = 0L

    suspend fun start(context: Context): JSONObject {
        val granted = ProxyActivity.requestPermissions(context, arrayOf(Manifest.permission.RECORD_AUDIO))
        if (granted[Manifest.permission.RECORD_AUDIO] != true) throw BridgeError.denied(L10n.tr("Нет доступа к микрофону", "No access to the microphone"))
        synchronized(lock) {
            release(deleteFile = true)
            val dir = File(context.cacheDir, "hz-audio")
            if (!dir.isDirectory && !dir.mkdirs()) throw BridgeError.internal(L10n.tr("Нет места для записи", "No room for the recording"))
            dir.listFiles()?.forEach { if (System.currentTimeMillis() - it.lastModified() > 24 * 3600_000L) it.delete() }
            val out = File(dir, "voice-${System.currentTimeMillis()}.m4a")
            val r = if (Build.VERSION.SDK_INT >= 31) MediaRecorder(context) else @Suppress("DEPRECATION") MediaRecorder()
            try {
                r.setAudioSource(MediaRecorder.AudioSource.MIC)
                r.setOutputFormat(MediaRecorder.OutputFormat.MPEG_4)
                r.setAudioEncoder(MediaRecorder.AudioEncoder.AAC)
                r.setAudioChannels(1)
                r.setAudioSamplingRate(SAMPLE_RATE)
                r.setAudioEncodingBitRate(BIT_RATE)
                r.setOutputFile(out.absolutePath)
                r.prepare()
                r.start()
            } catch (e: Exception) {
                Log.w(TAG, "recorder failed to start", e)
                r.release()
                out.delete()
                throw BridgeError.internal(L10n.tr("Не удалось включить микрофон", "Couldn't turn on the microphone"))
            }
            recorder = r
            file = out
            startedAt = SystemClock.elapsedRealtime()
        }
        return JSONObject()
    }

    fun stop(): JSONObject = synchronized(lock) {
        val r = recorder ?: throw BridgeError.invalidArgs(L10n.tr("Запись не идёт", "Not recording"))
        val f = file!!
        val duration = SystemClock.elapsedRealtime() - startedAt
        recorder = null
        file = null
        try {
            r.stop()
        } catch (e: RuntimeException) {
            // MediaRecorder throws when nothing usable was recorded (stopped right after start).
            f.delete()
            throw BridgeError.cancelled(L10n.tr("Запись слишком короткая", "The recording is too short"))
        } finally {
            r.release()
        }
        JSONObject().put("path", f.absolutePath).put("mime", "audio/mp4").put("duration_ms", duration)
    }

    fun cancel(): JSONObject {
        synchronized(lock) { release(deleteFile = true) }
        return JSONObject()
    }

    fun level(): JSONObject {
        val amplitude = synchronized(lock) {
            try {
                recorder?.maxAmplitude ?: 0
            } catch (e: IllegalStateException) {
                0
            }
        }
        return JSONObject().put("level", levelOf(amplitude).toDouble())
    }

    /** Peak amplitude since the last call (0…32767) → 0…1 on a 50 dB scale (speech sits in the middle). */
    fun levelOf(amplitude: Int): Float {
        if (amplitude <= 0) return 0f
        val db = 20 * log10(amplitude / 32767.0)
        return ((db + 50) / 50).coerceIn(0.0, 1.0).toFloat()
    }

    private fun release(deleteFile: Boolean) {
        recorder?.let { r ->
            try {
                r.stop()
            } catch (e: RuntimeException) {
                // Not started or nothing recorded: nothing to keep.
            }
            r.release()
        }
        if (deleteFile) file?.delete()
        recorder = null
        file = null
    }
}
