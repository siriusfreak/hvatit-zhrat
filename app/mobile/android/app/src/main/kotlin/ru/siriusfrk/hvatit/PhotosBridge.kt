package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.MediaStore
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import org.json.JSONArray
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.requireString

/**
 * `photos.*` and `camera.capture`. Library access and the scanner differ by flavor ([LibraryScanner]: `auto` reads
 * MediaStore and labels photos with ML Kit, `play` has no media permission at all); the system Photo Picker, the
 * camera and the export work the same in both.
 */
object PhotosBridge {
    fun status(context: Context): JSONObject = JSONObject()
        .put("status", LibraryScanner.access(context))
        .put("auto_supported", LibraryScanner.SUPPORTED)

    suspend fun request(context: Context): JSONObject {
        LibraryScanner.request(context)
        return status(context)
    }

    suspend fun manageLimited(context: Context): JSONObject {
        LibraryScanner.manageLimited(context)
        return JSONObject()
    }

    suspend fun scan(context: Context, a: JSONObject): JSONObject {
        val since = a.optLong("since_ms", 0L)
        val limit = a.optInt("limit", 200).coerceIn(1, 1000)
        val cursor = a.optString("cursor", "")
        return LibraryScanner.scan(context, since, limit, cursor)
    }

    /** `photos.export`: an asset of `photos.scan` (MediaStore `_ID`) or a `content://` URI → JPEG in the cache. */
    fun export(context: Context, a: JSONObject): JSONObject {
        val id = a.requireString("id")
        val maxEdge = a.optInt("max_edge", Images.DEFAULT_MAX_EDGE).coerceIn(64, 8192)
        val quality = a.optDouble("quality", Images.DEFAULT_QUALITY.toDouble()).toFloat()
        val uri = assetUri(id)
        if (uri.scheme != "content") throw BridgeError.invalidArgs("Неизвестный id фото")
        if (id.all { it.isDigit() } && !LibraryScanner.canRead(context)) {
            throw BridgeError.denied("Нет доступа к фото")
        }
        val written = try {
            val name = if (id.all { it.isDigit() }) "asset-$id-$maxEdge" else "uri-${id.hashCode().toUInt()}-$maxEdge"
            Images.importJpeg(context, uri, "export", maxEdge, quality, name)
        } catch (e: java.io.FileNotFoundException) {
            throw BridgeError.notFound("Фото больше нет в галерее")
        }
        return JSONObject()
            .put("path", written.path)
            .put("width", written.width)
            .put("height", written.height)
            .put("bytes", written.bytes)
    }

    /** `photos.pick`: the system Photo Picker (no permission needed); every item becomes a JPEG ≤ 2048 px. */
    suspend fun pick(context: Context, a: JSONObject): JSONObject {
        val max = a.optInt("max", 10).coerceIn(1, maxPickable())
        val request = PickVisualMediaRequest.Builder()
            .setMediaType(ActivityResultContracts.PickVisualMedia.ImageOnly)
            .build()
        // hold: the picked URIs are readable only while the Activity that received them is alive.
        val outcome = ProxyActivity.startForResult(hold = true) { ctx ->
            if (max > 1) ActivityResultContracts.PickMultipleVisualMedia(max).createIntent(ctx, request)
            else ActivityResultContracts.PickVisualMedia().createIntent(ctx, request)
        }
        try {
            val uris: List<Uri> = if (max > 1) {
                ActivityResultContracts.PickMultipleVisualMedia(max).parseResult(outcome.resultCode, outcome.data)
            } else {
                listOfNotNull(ActivityResultContracts.PickVisualMedia().parseResult(outcome.resultCode, outcome.data))
            }
            if (uris.isEmpty()) throw BridgeError.cancelled("Фото не выбраны")
            val items = JSONArray()
            for (uri in uris.take(max)) {
                val w = Images.importJpeg(context, uri, "pick", Images.DEFAULT_MAX_EDGE, Images.DEFAULT_QUALITY)
                items.put(
                    JSONObject()
                        .put("path", w.path)
                        .put("taken_ms", w.takenMs ?: JSONObject.NULL)
                        .put("width", w.width)
                        .put("height", w.height),
                )
            }
            return JSONObject().put("items", items)
        } finally {
            outcome.release()
        }
    }

    /**
     * `camera.capture`: the system camera app writes straight into our cache through the FileProvider. The app
     * declares no CAMERA permission on purpose: with it declared but not granted, ACTION_IMAGE_CAPTURE throws.
     */
    suspend fun capture(context: Context): JSONObject {
        val file = Images.cameraFile(context)
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
        val outcome = ProxyActivity.startForResult {
            Intent(MediaStore.ACTION_IMAGE_CAPTURE)
                .putExtra(MediaStore.EXTRA_OUTPUT, uri)
                .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION)
        }
        if (outcome.resultCode != Activity.RESULT_OK || !file.isFile || file.length() == 0L) {
            file.delete()
            throw BridgeError.cancelled("Снимок не сделан")
        }
        val w = Images.normalizeInPlace(context, file, Images.DEFAULT_MAX_EDGE, Images.DEFAULT_QUALITY)
        return JSONObject()
            .put("path", w.path)
            .put("width", w.width)
            .put("height", w.height)
            .put("bytes", w.bytes)
            .put("taken_ms", System.currentTimeMillis())
    }

    /** MediaStore `_ID` (what `photos.scan` returns) or a full `content://` URI. */
    fun assetUri(id: String): Uri = when {
        id.isNotEmpty() && id.all { it.isDigit() } ->
            ContentUris.withAppendedId(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, id.toLong())
        else -> id.toUri()
    }

    private fun maxPickable(): Int = if (android.os.Build.VERSION.SDK_INT >= 33) {
        MediaStore.getPickImagesMaxLimit().coerceAtLeast(2)
    } else {
        100
    }
}
