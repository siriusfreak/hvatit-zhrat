package ru.siriusfrk.hvatit

import android.app.Activity
import android.content.ContentUris
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.util.Log
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.RequiresApi
import androidx.core.content.FileProvider
import androidx.core.net.toUri
import org.json.JSONArray
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.requireString

/**
 * `photos.*` and `camera.capture`. Library access and the scanner differ by flavor ([LibraryScanner]: `auto` reads
 * MediaStore and labels photos with ML Kit, `play` has no media permission at all); the system Photo Picker, the
 * camera and the export work the same in both. `photos.delete` (the gallery cleanup) needs Android 11+ and the
 * `auto` flavor: see [delete].
 */
object PhotosBridge {
    fun status(context: Context): JSONObject = JSONObject()
        .put("status", LibraryScanner.access(context))
        .put("auto_supported", LibraryScanner.SUPPORTED)
        .put("delete_supported", deleteSupported())

    /**
     * Android 11+ moves a batch to the trash behind ONE system confirmation (`MediaStore.createTrashRequest`), and
     * the trash keeps it 30 days. Android 8–10 has no batch request: deleting another app's photos there means a
     * RecoverableSecurityException and a dialog per photo (Android 10) or the legacy write permission this app does
     * not have (8–9). Rather than a dialog per photo, the cleanup is not offered there: `unavailable`. The `play`
     * flavor finds no gallery photos at all, so there is nothing to delete.
     */
    fun deleteSupported(): Boolean = LibraryScanner.SUPPORTED && Build.VERSION.SDK_INT >= Build.VERSION_CODES.R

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

    /**
     * `photos.delete`: MediaStore `_ID`s of `photos.scan` → the trash, after one system confirmation for all of them.
     * Rust calls it only with photos of confirmed meals, in the foreground; this side checks again what only it sees:
     * - an `_ID` MediaStore does not show (deleted, already trashed, outside a partial selection, not a library id),
     *   or whose capture time is not the scan's `taken_ms` any more, is `missing`: `_ID`s are reassigned when the
     *   media database is rebuilt (Media Storage data cleared, a restore, some OS upgrades), and then name another
     *   photo;
     * - a favourite (`IS_FAVORITE`) is `kept` and left alone;
     * - no window on screen (the proxy could not start): `not_shown`, nothing asked;
     * - not `RESULT_OK` is `cancelled`; a request MediaStore refuses to build is narrowed to the URIs it accepts (no
     *   second dialog), the refused ones are `failed`; after OK, a photo still visible is `failed`.
     */
    suspend fun delete(context: Context, a: JSONObject): JSONObject {
        if (!deleteSupported() || Build.VERSION.SDK_INT < Build.VERSION_CODES.R) {
            throw BridgeError.unavailable(L10n.tr("Удалять фото из галереи можно с Android 11", "Deleting photos from the gallery needs Android 11 or newer"))
        }
        if (!LibraryScanner.canRead(context)) throw BridgeError.denied(L10n.tr("Нет доступа к фото", "No access to photos"))
        val arr = a.optJSONArray("ids") ?: throw BridgeError.invalidArgs(L10n.tr("Нет списка фото", "No list of photos"))
        val times = a.optJSONArray("taken_ms")
        val expected = LinkedHashMap<String, Long>()
        for (i in 0 until arr.length()) {
            val id = arr.optString(i, "")
            if (id.isNotEmpty() && id !in expected) expected[id] = times?.optLong(i, 0L) ?: 0L
        }
        val missing = ArrayList<String>()
        val kept = ArrayList<String>()
        val targets = ArrayList<String>()
        val rows = rows(context, expected.keys.filter { id -> id.all { it.isDigit() } })
        for ((id, want) in expected) {
            val row = rows[id]
            when {
                // Fail closed: no fingerprint, or another capture time than the scan saw, is not this photo.
                row == null || want <= 0L || takenMs(context, id, row) != want -> missing += id
                row.favorite -> kept += id
                else -> targets += id
            }
        }
        val result = JSONObject().put("missing", JSONArray(missing)).put("kept", JSONArray(kept))
        if (targets.isEmpty()) return result.put("deleted", JSONArray())
        val uri = { id: String -> ContentUris.withAppendedId(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, id.toLong()) }
        val failed = ArrayList<String>()
        val request = try {
            MediaStore.createTrashRequest(context.contentResolver, targets.map(uri), true)
        } catch (e: Exception) {
            // One URI it refuses (IllegalArgumentException) must not fail the batch: keep the ones it accepts alone.
            Log.w("PhotosBridge", "trash request of ${targets.size} refused: ${e.javaClass.simpleName}")
            val good = targets.filter { id ->
                try {
                    MediaStore.createTrashRequest(context.contentResolver, listOf(uri(id)), true)
                    true
                } catch (_: Exception) {
                    false
                }
            }
            failed += targets.filter { it !in good }
            targets.retainAll(good.toSet())
            if (targets.isEmpty()) null
            else try {
                MediaStore.createTrashRequest(context.contentResolver, targets.map(uri), true)
            } catch (_: Exception) {
                failed += targets
                targets.clear()
                null
            }
        }
        result.put("failed", JSONArray(failed))
        if (request == null) return result.put("deleted", JSONArray())
        val outcome = try {
            ProxyActivity.startForSender(request.intentSender)
        } catch (e: BridgeError) {
            // The proxy could not come up (no window on screen, Android refused to start it): nothing was asked.
            if (e.code == "unavailable") return result.put("deleted", JSONArray()).put("not_shown", true)
            throw e
        }
        if (outcome.resultCode != Activity.RESULT_OK) {
            throw BridgeError.cancelled(L10n.tr("Фото не удалены: удаление отменено", "Photos not deleted: the deletion was cancelled"))
        }
        // Trashed items are hidden from queries: what MediaStore still shows was not moved.
        val still = rows(context, targets).keys
        failed += targets.filter { it in still }
        return result
            .put("deleted", JSONArray(targets.filter { it !in still }))
            .put("failed", JSONArray(failed))
    }

    private class MediaRow(val takenMs: Long?, val addedSec: Long, val favorite: Boolean)

    /** The scan's `taken_ms` of a row: DATE_TAKEN, else EXIF, else DATE_ADDED (LibraryScanner's order). */
    private fun takenMs(context: Context, id: String, row: MediaRow): Long =
        row.takenMs
            ?: Images.exifTakenMs(context, ContentUris.withAppendedId(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, id.toLong()))
            ?: (row.addedSec * 1000)

    /** These `_ID`s as MediaStore shows them now (trashed ones are hidden from queries on Android 11+). */
    @RequiresApi(Build.VERSION_CODES.R)
    private fun rows(context: Context, ids: List<String>): Map<String, MediaRow> {
        if (ids.isEmpty()) return emptyMap()
        val found = HashMap<String, MediaRow>()
        for (chunk in ids.chunked(500)) {
            val selection = "${MediaStore.Images.Media._ID} IN (${chunk.joinToString(",") { "?" }})"
            context.contentResolver.query(
                MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                arrayOf(
                    MediaStore.MediaColumns._ID,
                    MediaStore.MediaColumns.DATE_TAKEN,
                    MediaStore.MediaColumns.DATE_ADDED,
                    MediaStore.MediaColumns.IS_FAVORITE,
                ),
                selection,
                chunk.toTypedArray(),
                null,
            )?.use { c ->
                while (c.moveToNext()) {
                    val taken = if (c.isNull(1)) null else c.getLong(1).takeIf { it > 0 }
                    found[c.getLong(0).toString()] = MediaRow(taken, c.getLong(2), c.getInt(3) == 1)
                }
            }
        }
        return found
    }

    /** `photos.export`: an asset of `photos.scan` (MediaStore `_ID`) or a `content://` URI → JPEG in the cache. */
    fun export(context: Context, a: JSONObject): JSONObject {
        val id = a.requireString("id")
        val maxEdge = a.optInt("max_edge", Images.DEFAULT_MAX_EDGE).coerceIn(64, 8192)
        val quality = a.optDouble("quality", Images.DEFAULT_QUALITY.toDouble()).toFloat()
        val uri = assetUri(id)
        if (uri.scheme != "content") throw BridgeError.invalidArgs(L10n.tr("Неизвестный id фото", "Unknown photo id"))
        if (id.all { it.isDigit() } && !LibraryScanner.canRead(context)) {
            throw BridgeError.denied(L10n.tr("Нет доступа к фото", "No access to photos"))
        }
        val written = try {
            val name = if (id.all { it.isDigit() }) "asset-$id-$maxEdge" else "uri-${id.hashCode().toUInt()}-$maxEdge"
            Images.importJpeg(context, uri, "export", maxEdge, quality, name)
        } catch (e: java.io.FileNotFoundException) {
            throw BridgeError.notFound(L10n.tr("Фото больше нет в галерее", "The photo is no longer in the gallery"))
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
            if (uris.isEmpty()) throw BridgeError.cancelled(L10n.tr("Фото не выбраны", "No photos selected"))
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
            throw BridgeError.cancelled(L10n.tr("Снимок не сделан", "No picture taken"))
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
