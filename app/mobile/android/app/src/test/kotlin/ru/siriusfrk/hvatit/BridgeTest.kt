package ru.siriusfrk.hvatit

import org.json.JSONException
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.time.ZoneId
import java.time.ZonedDateTime

class BridgeTest {
    @Test
    fun errorShape() {
        val e = BridgeJson.error("denied", "Нет доступа")
        assertEquals("denied", e.getJSONObject("error").getString("code"))
        assertEquals("Нет доступа", e.getJSONObject("error").getString("message"))
    }

    @Test
    fun throwablesMapToContractCodes() {
        fun code(t: Throwable) = BridgeJson.fromThrowable(t).getJSONObject("error").getString("code")
        assertEquals("cancelled", code(BridgeError.cancelled()))
        assertEquals("denied", code(SecurityException("no")))
        assertEquals("invalid_args", code(JSONException("bad")))
        assertEquals("invalid_args", code(IllegalArgumentException("bad")))
        assertEquals("internal", code(IllegalStateException("boom")))
    }

    @Test
    fun bridgeErrorRejectsUnknownCodes() {
        assertThrows(IllegalArgumentException::class.java) { BridgeError("oops", "x") }
    }

    @Test
    fun emptyArgsAreAnEmptyObject() {
        assertFalse(BridgeJson.args("").keys().hasNext())
        assertEquals(2, BridgeJson.args("""{"since_ms": 1, "limit": 2}""").getInt("limit"))
    }

    @Test
    fun linksAreClassified() {
        assertEquals(Links.Kind.DEEPLINK, Links.classify("ru.siriusfrk.hvatit:/link?code=TEST-1234"))
        assertEquals(Links.Kind.DEEPLINK, Links.classify("hvatit://inbox"))
        assertEquals(Links.Kind.DEEPLINK, Links.classify("https://hvatit.siriusfrk.me/link?code=ABCD-EFGH"))
        assertEquals(Links.Kind.DEEPLINK, Links.classify("HTTPS://HVATIT.siriusfrk.me:443/link"))
        assertEquals(Links.Kind.AUTH_REDIRECT, Links.classify("ru.siriusfrk.hvatit:/oauth2/callback?code=x&state=y"))
        assertEquals(Links.Kind.AUTH_REDIRECT, Links.classify("ru.siriusfrk.hvatit://oauth2/callback?code=x"))
        assertEquals(Links.Kind.NONE, Links.classify("https://evil.example/link"))
        assertEquals(Links.Kind.NONE, Links.classify("https://hvatit.siriusfrk.me.evil.example/link"))
        assertEquals(Links.Kind.NONE, Links.classify("mailto:x@y"))
        assertEquals(Links.Kind.NONE, Links.classify("nonsense"))
    }

    @Test
    fun redactedLinksKeepNoQuery() {
        assertEquals("ru.siriusfrk.hvatit:/link?…", Links.redact("ru.siriusfrk.hvatit:/link?code=TEST-1234"))
        assertEquals("hvatit://inbox", Links.redact("hvatit://inbox"))
    }

    @Test
    fun exifTimes() {
        val berlin = ZoneId.of("Europe/Berlin")
        val withOffset = Images.parseExifTime("2026:12:24 13:05:09", "+03:00", "250", berlin)
        assertEquals(ZonedDateTime.of(2026, 12, 24, 10, 5, 9, 0, ZoneId.of("UTC")).toInstant().toEpochMilli() + 250, withOffset)
        val local = Images.parseExifTime("2026:07:01 12:00:00", null, null, berlin)
        assertEquals(ZonedDateTime.of(2026, 7, 1, 12, 0, 0, 0, berlin).toInstant().toEpochMilli(), local)
        assertEquals(null, Images.parseExifTime("0000:00:00 00:00:00", null, null, berlin))
        assertEquals(null, Images.parseExifTime("garbage", null, null, berlin))
        assertEquals(null, Images.parseExifTime(null, null, null, berlin))
        // A damaged offset falls back to the local zone.
        assertEquals(local, Images.parseExifTime("2026:07:01 12:00:00", "+99:99", null, berlin))
    }

    @Test
    fun scaling() {
        assertEquals(2048 to 1536, Images.targetSize(4032, 3024, 2048))
        assertEquals(1536 to 2048, Images.targetSize(3024, 4032, 2048))
        assertEquals(800 to 600, Images.targetSize(800, 600, 2048))
        assertEquals(1, Images.sampleSize(4000, 3000, 2048))
        assertEquals(2, Images.sampleSize(8000, 6000, 2048))
        assertEquals(4, Images.sampleSize(9000, 3000, 2048))
    }

    @Test
    fun deviceModelNames() {
        assertEquals("Google Pixel 8", AppBridge.deviceModel("Google", "Pixel 8"))
        assertEquals("samsung SM-S928B".replaceFirstChar { it.titlecase() }, AppBridge.deviceModel("samsung", "SM-S928B"))
        assertEquals("Xiaomi 14", AppBridge.deviceModel("Xiaomi", "Xiaomi 14"))
        assertEquals("Google", AppBridge.deviceModel("google", ""))
    }

    @Test
    fun sharesAreReadOnlyFromOtherAppsContent() {
        val own = setOf("ru.siriusfrk.hvatit.files", "ru.siriusfrk.hvatit.androidx-startup")
        assertTrue(ShareSources.accepts("content", "media", own))
        assertTrue(ShareSources.accepts("content", "com.google.android.apps.photos.contentprovider", own))
        assertTrue(ShareSources.accepts("CONTENT", "org.telegram.messenger.provider", own))
        // The app's own providers, also as another user's (`<user>@<authority>`) or in another case.
        assertFalse(ShareSources.accepts("content", "ru.siriusfrk.hvatit.files", own))
        assertFalse(ShareSources.accepts("content", "0@ru.siriusfrk.hvatit.files", own))
        assertFalse(ShareSources.accepts("content", "RU.SIRIUSFRK.HVATIT.FILES", own))
        assertFalse(ShareSources.accepts("content", "ru.siriusfrk.hvatit.androidx-startup", own))
        // Files are read with the app's own rights: never.
        assertFalse(ShareSources.accepts("file", "", own))
        assertFalse(ShareSources.accepts("file", null, own))
        assertFalse(ShareSources.accepts("android.resource", "com.example", own))
        assertFalse(ShareSources.accepts(null, "media", own))
        assertFalse(ShareSources.accepts("content", null, own))
        assertFalse(ShareSources.accepts("content", "", own))
    }

    @Test
    fun confirmAllCarriesTheNotificationsPayload() {
        assertEquals("confirm_all:hvatit://inbox?drafts=12:3,15:1", ConfirmAllWorker.reason("hvatit://inbox?drafts=12:3,15:1"))
        assertEquals("confirm_all", ConfirmAllWorker.reason(""))
    }

    @Test
    fun audioLevel() {
        assertEquals(0f, AudioBridge.levelOf(0), 0f)
        assertEquals(1f, AudioBridge.levelOf(32767), 1e-6f)
        val mid = AudioBridge.levelOf(1036) // ≈ −30 dB
        assertTrue("mid level $mid", mid > 0.35f && mid < 0.45f)
    }
}
