package ru.siriusfrk.hvatit

import android.content.Context
import org.json.JSONObject

/**
 * `play` flavor: no media permission (Google Play's photo and video policy), so no library scan. Photos come
 * through the system Photo Picker, the camera and "Share" ([PhotosBridge]); `photos.status` reports `restricted`
 * with `auto_supported: false` so the UI offers those instead of an access prompt.
 */
object LibraryScanner {
    const val SUPPORTED = false

    fun canRead(context: Context): Boolean = false

    fun access(context: Context): String = "restricted"

    @Suppress("RedundantSuspendModifier")
    suspend fun request(context: Context) {}

    @Suppress("RedundantSuspendModifier")
    suspend fun manageLimited(context: Context) {}

    fun scan(context: Context, sinceMs: Long, limit: Int, cursor: String): JSONObject =
        throw BridgeError.unavailable(L10n.tr("Эта версия не просматривает галерею сама: выберите фото или сфотографируйте", "This version doesn't browse the gallery by itself: pick photos or take one"))

    fun observeChanges(context: Context, onChange: () -> Unit): AutoCloseable? = null

    fun scheduleContentJob(context: Context) {}

    fun cancelContentJob(context: Context) {}

    fun rearmContentJob(context: Context) {}
}
