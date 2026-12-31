package ru.siriusfrk.hvatit

import android.Manifest
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.database.Cursor
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.util.Log
import android.util.Size
import androidx.annotation.RequiresApi
import androidx.core.content.ContextCompat
import androidx.core.content.edit
import com.google.android.gms.tasks.Tasks
import com.google.mlkit.vision.common.InputImage
import com.google.mlkit.vision.label.ImageLabeler
import com.google.mlkit.vision.label.ImageLabeling
import com.google.mlkit.vision.label.defaults.ImageLabelerOptions
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.TimeUnit

/**
 * `auto` flavor: the photo library without a picker. MediaStore is read incrementally with [ScanCursor]; only camera
 * pictures count (`DCIM/…`, `Pictures/Camera/`; never screenshots, other apps' saved images in `Pictures/` or GIFs);
 * every returned asset is labelled on the phone by ML Kit (bundled model, works offline) on a 512 px thumbnail and
 * classified by [FoodRules]. Nothing here uploads anything: Rust decides what to export.
 */
object LibraryScanner {
    const val SUPPORTED = true

    private const val TAG = "hvatit"
    private const val PREFS = "hvatit_photos"
    private const val KEY_REQUESTED = "requested"
    private const val THUMB_EDGE = 512
    private const val LABEL_TIMEOUT_S = 15L
    private const val OBSERVER_DEBOUNCE_MS = 2_000L

    private val BURST = Regex("BURST(\\d+)", RegexOption.IGNORE_CASE)

    private val labeler: ImageLabeler by lazy {
        // Low threshold: FoodRules applies its own per-label minimums; the rest are reported as context.
        ImageLabeling.getClient(ImageLabelerOptions.Builder().setConfidenceThreshold(0.3f).build())
    }

    private fun permissions(): Array<String> = when {
        Build.VERSION.SDK_INT >= 34 ->
            arrayOf(Manifest.permission.READ_MEDIA_IMAGES, Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED)
        Build.VERSION.SDK_INT >= 33 -> arrayOf(Manifest.permission.READ_MEDIA_IMAGES)
        else -> arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
    }

    private fun granted(context: Context, permission: String) =
        ContextCompat.checkSelfPermission(context, permission) == PackageManager.PERMISSION_GRANTED

    private fun full(context: Context): Boolean = if (Build.VERSION.SDK_INT >= 33) {
        granted(context, Manifest.permission.READ_MEDIA_IMAGES)
    } else {
        granted(context, Manifest.permission.READ_EXTERNAL_STORAGE)
    }

    /** Android 14+: only the photos the person picked ("Select photos"). */
    private fun limited(context: Context): Boolean = Build.VERSION.SDK_INT >= 34 && !full(context) &&
        granted(context, Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED)

    fun canRead(context: Context): Boolean = full(context) || limited(context)

    fun access(context: Context): String = when {
        full(context) -> "authorized"
        limited(context) -> "limited"
        // Android does not say "asked before": remembered here.
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(KEY_REQUESTED, false) -> "denied"
        else -> "not_determined"
    }

    suspend fun request(context: Context) {
        if (full(context)) return
        ProxyActivity.requestPermissions(context, permissions())
        markRequested(context)
    }

    /** Android 14+: the same request again shows "select more photos"; earlier versions ask for full access. */
    suspend fun manageLimited(context: Context) {
        ProxyActivity.requestPermissions(context, permissions(), always = Build.VERSION.SDK_INT >= 34)
        markRequested(context)
    }

    private fun markRequested(context: Context) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit { putBoolean(KEY_REQUESTED, true) }
    }

    /** `photos.scan`: assets after the cursor (or taken after [sinceMs]), ascending by capture time. */
    fun scan(context: Context, sinceMs: Long, limit: Int, cursor: String): JSONObject {
        if (!canRead(context)) throw BridgeError.denied(L10n.tr("Нет доступа к фото", "No access to photos"))
        val rows = if (Build.VERSION.SDK_INT >= 30) queryByGeneration(context, sinceMs, limit, cursor)
        else queryByDateAdded(context, sinceMs, limit, cursor)
        val assets = rows.rows.mapNotNull { asset(context, it) }.sortedBy { it.optLong("taken_ms") }
        return JSONObject()
            .put("assets", JSONArray().also { a -> assets.forEach { a.put(it) } })
            .put("cursor", rows.cursor.encode())
            .put("more", rows.more)
    }

    private class Row(
        val id: Long,
        val takenMs: Long?,
        val addedSec: Long,
        val width: Int,
        val height: Int,
        val orientation: Int,
        val name: String,
    )

    private class Page(val rows: List<Row>, val cursor: ScanCursor, val more: Boolean)

    /** `content://media/external/images/media`: every image on the shared storage volumes. */
    private val collection: Uri
        get() = MediaStore.Images.Media.EXTERNAL_CONTENT_URI

    /**
     * API 30+: by GENERATION_MODIFIED ([ScanCursor.Generation]): a picture published after a scan (pending while it
     * ran) has moved past that scan's cursor.
     */
    @RequiresApi(30)
    private fun queryByGeneration(context: Context, sinceMs: Long, limit: Int, cursor: String): Page {
        val version = MediaStore.getVersion(context, MediaStore.VOLUME_EXTERNAL)
        val generationAtStart = MediaStore.getGeneration(context, MediaStore.VOLUME_EXTERNAL)
        val decoded = ScanCursor.decode(cursor) as? ScanCursor.Generation
        val previous = if (decoded != null && decoded.version == version) decoded else {
            if (decoded != null) Log.i(TAG, "MediaStore was rebuilt: scanning again from since_ms")
            ScanPaging.firstGeneration(version)
        }
        val (after, afterArgs) = ScanPaging.generationSelection(previous)
        val selection = StringBuilder(after)
            .append(" AND ${MediaStore.MediaColumns.IS_PENDING} = 0")
            .append(" AND ").append(cameraFilter(relativePath = true))
        val args = afterArgs.toMutableList()
        appendSince(selection, args, sinceMs)
        val generation = MediaStore.MediaColumns.GENERATION_MODIFIED
        return query(context, baseProjection + generation, selection, args, ScanPaging.GENERATION_ORDER, generation) {
            ScanPaging.byGeneration(previous, it, limit, generationAtStart)
        }
    }

    /** API 26–29: by DATE_ADDED, settling behind the clock ([ScanCursor.Added]). */
    private fun queryByDateAdded(context: Context, sinceMs: Long, limit: Int, cursor: String): Page {
        val previous = ScanCursor.decode(cursor) as? ScanCursor.Added ?: ScanCursor.Added(0)
        val added = MediaStore.MediaColumns.DATE_ADDED
        val selection = StringBuilder("$added > ?")
            .append(" AND ").append(cameraFilter(relativePath = Build.VERSION.SDK_INT >= 29))
        val args = mutableListOf(previous.doneSec.toString())
        if (Build.VERSION.SDK_INT >= 29) selection.append(" AND ${MediaStore.MediaColumns.IS_PENDING} = 0")
        appendSince(selection, args, sinceMs)
        val nowSec = System.currentTimeMillis() / 1000
        return query(context, baseProjection, selection, args, "$added ASC, ${MediaStore.MediaColumns._ID} ASC", added) {
            ScanPaging.byAdded(previous, it, limit, nowSec)
        }
    }

    /**
     * Runs the query and lets [page] pick the rows (it reads at most one row past its page); [keyColumn] is the
     * order key ScanPaging sees.
     */
    private fun query(
        context: Context,
        projection: Array<String>,
        selection: CharSequence,
        args: List<String>,
        order: String,
        keyColumn: String,
        page: (Iterator<ScanPaging.Row>) -> ScanPaging.Page<*>,
    ): Page {
        val rows = HashMap<Long, Row>()
        val picked = context.contentResolver.query(
            collection, projection, selection.toString(), args.toTypedArray(), order,
        )?.use { c ->
            val key = c.getColumnIndexOrThrow(keyColumn)
            page(
                iterator {
                    while (c.moveToNext()) {
                        val r = row(c)
                        rows[r.id] = r
                        yield(ScanPaging.Row(r.id, c.getLong(key)))
                    }
                },
            )
        } ?: throw BridgeError.unavailable(L10n.tr("Галерея недоступна", "The gallery is unavailable"))
        return Page(picked.ids.mapNotNull { rows[it] }, picked.next, picked.more)
    }

    private val baseProjection = arrayOf(
        MediaStore.MediaColumns._ID,
        MediaStore.MediaColumns.DATE_TAKEN,
        MediaStore.MediaColumns.DATE_ADDED,
        MediaStore.MediaColumns.WIDTH,
        MediaStore.MediaColumns.HEIGHT,
        MediaStore.MediaColumns.ORIENTATION,
        MediaStore.MediaColumns.DISPLAY_NAME,
    )

    private fun row(c: Cursor): Row {
        val taken = c.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_TAKEN)
        return Row(
            id = c.getLong(c.getColumnIndexOrThrow(MediaStore.MediaColumns._ID)),
            takenMs = if (c.isNull(taken)) null else c.getLong(taken).takeIf { it > 0 },
            addedSec = c.getLong(c.getColumnIndexOrThrow(MediaStore.MediaColumns.DATE_ADDED)),
            width = c.getInt(c.getColumnIndexOrThrow(MediaStore.MediaColumns.WIDTH)),
            height = c.getInt(c.getColumnIndexOrThrow(MediaStore.MediaColumns.HEIGHT)),
            orientation = c.getInt(c.getColumnIndexOrThrow(MediaStore.MediaColumns.ORIENTATION)),
            name = c.getString(c.getColumnIndexOrThrow(MediaStore.MediaColumns.DISPLAY_NAME)) ?: "",
        )
    }

    /**
     * Camera pictures: the `DCIM/` tree (where camera apps write) and `Pictures/Camera/` (a few phones), never
     * screenshots (some phones keep them in `DCIM/Screenshots`), other apps' folders in `Pictures/` or GIFs. Not by
     * `OWNER_PACKAGE_NAME`: MediaProvider answers a query that filters on it with the app's own files only,
     * whatever the permission.
     */
    private fun cameraFilter(relativePath: Boolean): String {
        val clause = if (relativePath) {
            val path = MediaStore.MediaColumns.RELATIVE_PATH
            "(($path LIKE 'DCIM/%' OR $path LIKE 'Pictures/Camera/%') AND $path NOT LIKE '%screenshot%')"
        } else {
            // API 26–28: no RELATIVE_PATH; the deprecated DATA column holds the absolute path.
            @Suppress("DEPRECATION")
            val data = MediaStore.MediaColumns.DATA
            "(($data LIKE '%/DCIM/%' OR $data LIKE '%/Pictures/Camera/%') AND $data NOT LIKE '%screenshot%')"
        }
        return "$clause AND ${MediaStore.MediaColumns.MIME_TYPE} != 'image/gif'"
    }

    private fun appendSince(selection: StringBuilder, args: MutableList<String>, sinceMs: Long) {
        if (sinceMs <= 0) return
        val taken = MediaStore.MediaColumns.DATE_TAKEN
        selection.append(" AND ($taken >= ? OR (($taken IS NULL OR $taken <= 0) AND ${MediaStore.MediaColumns.DATE_ADDED} >= ?))")
        args += sinceMs.toString()
        args += (sinceMs / 1000).toString()
    }

    private fun asset(context: Context, r: Row): JSONObject? {
        val uri = ContentUris.withAppendedId(collection, r.id)
        val thumb = try {
            thumbnail(context, uri)
        } catch (e: Exception) {
            // MediaProvider has no thumbnail for it (an unusual format, a file still being written): decode the
            // picture itself. Only a picture that is gone altogether is left out.
            try {
                Images.decodeScaled(context, uri, THUMB_EDGE)
            } catch (gone: java.io.FileNotFoundException) {
                return null
            } catch (other: Exception) {
                Log.w(TAG, "no thumbnail of ${r.id}: ${e.javaClass.simpleName}, ${other.javaClass.simpleName}")
                null
            }
        }
        val verdict = thumb?.let { bitmap ->
            try {
                val labels = Tasks.await(labeler.process(InputImage.fromBitmap(bitmap, 0)), LABEL_TIMEOUT_S, TimeUnit.SECONDS)
                FoodRules.classify(labels.map { it.text to it.confidence })
            } catch (e: Exception) {
                Log.w(TAG, "labeling of ${r.id} failed: ${e.javaClass.simpleName}")
                null
            } finally {
                bitmap.recycle()
            }
        } ?: FoodRules.Verdict("other", 0f, emptyList())
        val rotated = r.orientation == 90 || r.orientation == 270
        val takenMs = r.takenMs ?: Images.exifTakenMs(context, uri) ?: r.addedSec * 1000
        return JSONObject()
            .put("id", r.id.toString())
            .put("taken_ms", takenMs)
            .put("width", if (rotated) r.height else r.width)
            .put("height", if (rotated) r.width else r.height)
            .put("kind", verdict.kind)
            .put("score", verdict.score.toDouble())
            .put("labels", JSONArray().also { a -> verdict.labels.forEach { (t, c) -> a.put(JSONArray().put(t).put(c.toDouble())) } })
            .put("screenshot", false)
            .put("burst", BURST.find(r.name)?.value?.uppercase() ?: "")
    }

    private fun thumbnail(context: Context, uri: Uri): Bitmap = if (Build.VERSION.SDK_INT >= 29) {
        context.contentResolver.loadThumbnail(uri, Size(THUMB_EDGE, THUMB_EDGE), null)
    } else {
        Images.decodeScaled(context, uri, THUMB_EDGE)
    }

    /** `photos_changed` while the app is on screen (debounced: a burst of shots is one event). */
    fun observeChanges(context: Context, onChange: () -> Unit): AutoCloseable? {
        if (!canRead(context)) return null
        val handler = Handler(Looper.getMainLooper())
        val fire = Runnable { onChange() }
        val observer = object : ContentObserver(handler) {
            override fun onChange(selfChange: Boolean) {
                handler.removeCallbacks(fire)
                handler.postDelayed(fire, OBSERVER_DEBOUNCE_MS)
            }
        }
        context.contentResolver.registerContentObserver(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true, observer)
        return AutoCloseable {
            context.contentResolver.unregisterContentObserver(observer)
            handler.removeCallbacks(fire)
        }
    }

    /** `bg.schedule`: the MediaStore content-URI job ([MediaScanJobService]) waits while the library may be read. */
    fun scheduleContentJob(context: Context) = MediaScanJobService.enable(context)

    fun cancelContentJob(context: Context) = MediaScanJobService.disable(context)

    /** Content-URI jobs do not survive a reboot: re-armed at process start and boot when they were on. */
    fun rearmContentJob(context: Context) = MediaScanJobService.rearm(context)
}
