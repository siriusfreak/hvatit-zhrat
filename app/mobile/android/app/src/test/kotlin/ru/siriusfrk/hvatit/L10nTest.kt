package ru.siriusfrk.hvatit

import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.Locale

class L10nTest {
    /** «System» (no choice from Rust yet): ru* → Russian, anything else → English, as the core decides. */
    @Test
    fun systemFollowsTheDefaultLocale() {
        val was = Locale.getDefault()
        try {
            Locale.setDefault(Locale.forLanguageTag("ru-RU"))
            assertEquals("Вход отменён", L10n.tr("Вход отменён", "Sign-in cancelled"))
            Locale.setDefault(Locale.forLanguageTag("de-DE"))
            assertEquals("Sign-in cancelled", L10n.tr("Вход отменён", "Sign-in cancelled"))
            assertEquals("Cancelled", BridgeError.cancelled().message)
        } finally {
            Locale.setDefault(was)
        }
    }
}
