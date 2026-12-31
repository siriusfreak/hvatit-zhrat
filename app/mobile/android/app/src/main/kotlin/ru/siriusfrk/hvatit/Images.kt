package ru.siriusfrk.hvatit

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.net.Uri
import android.os.Build
import androidx.core.graphics.scale
import androidx.exifinterface.media.ExifInterface
import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.time.LocalDateTime
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.format.DateTimeFormatter
import java.time.format.DateTimeParseException
import java.util.UUID
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Image files for the API: any image Android decodes (HEIC included) → upright JPEG, longest edge ≤ max, in the
 * app's cache directory. Re-encoding drops EXIF, so no GPS or device data leaves the phone with the bytes.
 */
object Images {
    const val DEFAULT_MAX_EDGE = 2048
    const val DEFAULT_QUALITY = 0.85f

    /** Files in a cache subdirectory older than this are removed when a new one is written there. */
    private const val CACHE_TTL_MS = 24 * 60 * 60 * 1000L

    class Written(val path: String, val width: Int, val height: Int, val bytes: Long, val takenMs: Long?)

    /**
     * Decodes [uri], scales it to ≤ [maxEdge] px and writes `cacheDir/hz-<dir>/<name>.jpg`. [name] defaults to
     * a random one; a stable name makes a repeated export replace its previous file.
     */
    fun importJpeg(context: Context, uri: Uri, dir: String, maxEdge: Int, quality: Float, name: String? = null): Written {
        val takenMs = exifTakenMs(context, uri)
        val bitmap = decodeScaled(context, uri, maxEdge)
        try {
            val out = outputFile(context, dir, name ?: UUID.randomUUID().toString())
            val bytes = replaceWithJpeg(bitmap, out, quality)
            return Written(out.absolutePath, bitmap.width, bitmap.height, bytes, takenMs)
        } finally {
            bitmap.recycle()
        }
    }

    /** The same for a file the app already owns (the camera's output): replaced by the scaled JPEG. */
    fun normalizeInPlace(context: Context, file: File, maxEdge: Int, quality: Float): Written {
        val uri = Uri.fromFile(file)
        val takenMs = exifTakenMs(context, uri)
        val bitmap = decodeScaled(context, uri, maxEdge)
        try {
            val bytes = replaceWithJpeg(bitmap, file, quality)
            return Written(file.absolutePath, bitmap.width, bitmap.height, bytes, takenMs)
        } finally {
            bitmap.recycle()
        }
    }

    /**
     * Writes [bitmap] next to [target] and renames it over [target]: another pass may be uploading the previous
     * file of the same name, which keeps reading the old bytes instead of a file truncated under it. Returns the
     * size written.
     */
    fun replaceWithJpeg(bitmap: Bitmap, target: File, quality: Float): Long {
        val tmp = File(target.parentFile, ".${target.name}.${UUID.randomUUID()}.tmp")
        try {
            writeJpeg(bitmap, tmp, quality)
            val bytes = tmp.length()
            if (!tmp.renameTo(target)) throw BridgeError.internal(L10n.tr("Не удалось сохранить картинку", "Couldn't save the image"))
            return bytes
        } finally {
            tmp.delete() // gone already after the rename
        }
    }

    /** Upright bitmap with its longest edge ≤ [maxEdge]. */
    fun decodeScaled(context: Context, uri: Uri, maxEdge: Int): Bitmap {
        require(maxEdge > 0) { "max_edge must be positive" }
        if (Build.VERSION.SDK_INT >= 28) {
            val source = ImageDecoder.createSource(context.contentResolver, uri)
            return ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                decoder.isMutableRequired = false
                val (w, h) = targetSize(info.size.width, info.size.height, maxEdge)
                if (w != info.size.width || h != info.size.height) decoder.setTargetSize(w, h)
            }
        }
        // API 26–27: BitmapFactory has no HEIC and ignores EXIF orientation.
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        open(context, uri).use { BitmapFactory.decodeStream(it, null, bounds) }
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0) throw BridgeError.invalidArgs(L10n.tr("Это не картинка", "This isn't an image"))
        val options = BitmapFactory.Options().apply {
            inSampleSize = sampleSize(bounds.outWidth, bounds.outHeight, maxEdge)
        }
        var bitmap = open(context, uri).use { BitmapFactory.decodeStream(it, null, options) }
            ?: throw BridgeError.invalidArgs(L10n.tr("Картинку не удалось прочитать", "Couldn't read the image"))
        val (w, h) = targetSize(bitmap.width, bitmap.height, maxEdge)
        if (w != bitmap.width || h != bitmap.height) {
            bitmap = bitmap.scale(w, h).also { if (it !== bitmap) bitmap.recycle() }
        }
        val degrees = exifRotation(context, uri)
        if (degrees != 0) {
            val m = Matrix().apply { postRotate(degrees.toFloat()) }
            bitmap = Bitmap.createBitmap(bitmap, 0, 0, bitmap.width, bitmap.height, m, true).also {
                if (it !== bitmap) bitmap.recycle()
            }
        }
        return bitmap
    }

    /** Width and height scaled down (never up) so that the longest edge is ≤ [maxEdge]. */
    fun targetSize(width: Int, height: Int, maxEdge: Int): Pair<Int, Int> {
        val longest = max(width, height)
        if (longest <= maxEdge || longest <= 0) return width to height
        val scale = maxEdge.toDouble() / longest
        return max(1, (width * scale).roundToInt()) to max(1, (height * scale).roundToInt())
    }

    /** The largest power-of-two subsampling that keeps the decoded image ≥ [maxEdge] on its longest edge. */
    fun sampleSize(width: Int, height: Int, maxEdge: Int): Int {
        var sample = 1
        val longest = max(width, height)
        while (longest / (sample * 2) >= maxEdge) sample *= 2
        return sample
    }

    fun writeJpeg(bitmap: Bitmap, out: File, quality: Float) {
        val q = (quality.coerceIn(0.1f, 1f) * 100).roundToInt()
        FileOutputStream(out).use { stream ->
            if (!bitmap.compress(Bitmap.CompressFormat.JPEG, q, stream)) {
                throw BridgeError.internal(L10n.tr("Не удалось сжать картинку", "Couldn't compress the image"))
            }
        }
    }

    /** Capture time from EXIF (DateTimeOriginal + OffsetTimeOriginal), or null. */
    fun exifTakenMs(context: Context, uri: Uri): Long? = try {
        open(context, uri).use { stream ->
            val exif = ExifInterface(stream)
            parseExifTime(
                exif.getAttribute(ExifInterface.TAG_DATETIME_ORIGINAL)
                    ?: exif.getAttribute(ExifInterface.TAG_DATETIME_DIGITIZED),
                exif.getAttribute(ExifInterface.TAG_OFFSET_TIME_ORIGINAL)
                    ?: exif.getAttribute(ExifInterface.TAG_OFFSET_TIME_DIGITIZED),
                exif.getAttribute(ExifInterface.TAG_SUBSEC_TIME_ORIGINAL),
                ZoneId.systemDefault(),
            )
        }
    } catch (e: Exception) {
        null
    }

    private val EXIF_TIME: DateTimeFormatter = DateTimeFormatter.ofPattern("yyyy:MM:dd HH:mm:ss")

    /**
     * `"2026:12:24 13:05:09"` + `"+01:00"` → epoch ms. Without an offset the time is local to [zone] (cameras
     * write local wall-clock time). Blank or zeroed values give null.
     */
    fun parseExifTime(dateTime: String?, offset: String?, subsec: String?, zone: ZoneId): Long? {
        val dt = dateTime?.trim()?.takeIf { it.length >= 19 && !it.startsWith("0000") } ?: return null
        val local = try {
            LocalDateTime.parse(dt.substring(0, 19), EXIF_TIME)
        } catch (e: DateTimeParseException) {
            return null
        }
        val millis = subsec?.trim()?.takeWhile { it.isDigit() }?.take(3)?.padEnd(3, '0')?.toIntOrNull() ?: 0
        val instant = offset?.trim()?.let { o ->
            try {
                OffsetDateTime.of(local, ZoneOffset.of(o)).toInstant()
            } catch (e: Exception) {
                null
            }
        } ?: local.atZone(zone).toInstant()
        return instant.toEpochMilli() + millis
    }

    private fun exifRotation(context: Context, uri: Uri): Int = try {
        open(context, uri).use { ExifInterface(it).rotationDegrees }
    } catch (e: Exception) {
        0
    }

    private fun open(context: Context, uri: Uri): InputStream =
        context.contentResolver.openInputStream(uri) ?: throw BridgeError.notFound(L10n.tr("Файл не найден", "File not found"))

    private fun outputFile(context: Context, dir: String, name: String): File {
        val folder = File(context.cacheDir, "hz-$dir")
        if (!folder.isDirectory && !folder.mkdirs()) throw BridgeError.internal(L10n.tr("Нет места в кэше", "No room in the cache"))
        val now = System.currentTimeMillis()
        folder.listFiles()?.forEach { if (now - it.lastModified() > CACHE_TTL_MS) it.delete() }
        val safe = name.replace(Regex("[^A-Za-z0-9._-]"), "_")
        return File(folder, "$safe.jpg")
    }

    /** A fresh file for the camera to write into (`cacheDir/hz-camera`, shared through the FileProvider). */
    fun cameraFile(context: Context): File = outputFile(context, "camera", "capture-" + UUID.randomUUID())
}
