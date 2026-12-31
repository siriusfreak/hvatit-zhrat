package ru.siriusfrk.hvatit

import android.annotation.SuppressLint
import android.content.Context
import android.content.SharedPreferences
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import androidx.core.content.edit
import org.json.JSONObject
import ru.siriusfrk.hvatit.BridgeJson.requireString
import java.security.GeneralSecurityException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * `secure.*` (tokens): AES-256-GCM with a non-exportable key in AndroidKeyStore, ciphertext in private
 * SharedPreferences. No user authentication on the key: background workers must read the tokens while the screen is
 * locked. The entry name is the GCM associated data, so a ciphertext cannot be moved to another key. A value that no
 * longer decrypts (the key was lost with a device restore, the store was wiped) reads as absent and is dropped: the
 * person signs in again.
 */
object SecureBridge {
    private const val TAG = "hvatit"
    private const val KEYSTORE = "AndroidKeyStore"
    private const val ALIAS = "ru.siriusfrk.hvatit.secure.v1"
    private const val PREFS = "hvatit_secure"
    private const val TRANSFORMATION = "AES/GCM/NoPadding"
    private const val TAG_BITS = 128

    private val lock = Any()

    fun get(context: Context, a: JSONObject): JSONObject {
        val name = a.requireString("key")
        val value = synchronized(lock) { read(context, name) }
        return JSONObject().put("value", value ?: JSONObject.NULL)
    }

    fun set(context: Context, a: JSONObject): JSONObject {
        val name = a.requireString("key")
        val value = a.requireString("value")
        synchronized(lock) {
            val sealed = seal(name, value)
            // commit, not apply: the tokens must be on disk before the call answers.
            @SuppressLint("ApplySharedPref")
            val saved = prefs(context).edit().putString(entry(name), sealed).commit()
            if (!saved) throw BridgeError.internal(L10n.tr("Не удалось сохранить данные входа", "Couldn't save the sign-in data"))
        }
        return JSONObject()
    }

    fun delete(context: Context, a: JSONObject): JSONObject {
        val name = a.requireString("key")
        synchronized(lock) { prefs(context).edit(commit = true) { remove(entry(name)) } }
        return JSONObject()
    }

    private fun read(context: Context, name: String): String? {
        val stored = prefs(context).getString(entry(name), null) ?: return null
        return try {
            open(name, stored)
        } catch (e: GeneralSecurityException) {
            Log.w(TAG, "secure entry '$name' no longer decrypts (${e.javaClass.simpleName}): dropped")
            prefs(context).edit(commit = true) { remove(entry(name)) }
            null
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "secure entry '$name' is malformed: dropped")
            prefs(context).edit(commit = true) { remove(entry(name)) }
            null
        }
    }

    private fun seal(name: String, value: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, key())
        cipher.updateAAD(name.toByteArray(Charsets.UTF_8))
        val ct = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
        return b64(cipher.iv) + ":" + b64(ct)
    }

    private fun open(name: String, stored: String): String {
        val parts = stored.split(':')
        require(parts.size == 2) { "bad entry" }
        val iv = Base64.decode(parts[0], Base64.NO_WRAP)
        val ct = Base64.decode(parts[1], Base64.NO_WRAP)
        val key = existingKey() ?: throw GeneralSecurityException("key is gone")
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
        cipher.updateAAD(name.toByteArray(Charsets.UTF_8))
        return String(cipher.doFinal(ct), Charsets.UTF_8)
    }

    private fun existingKey(): SecretKey? {
        val ks = KeyStore.getInstance(KEYSTORE).apply { load(null) }
        return (ks.getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey
    }

    private fun key(): SecretKey = existingKey() ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE).run {
        init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        generateKey()
    }

    private fun prefs(context: Context): SharedPreferences = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun entry(name: String) = "v1:$name"

    private fun b64(bytes: ByteArray) = Base64.encodeToString(bytes, Base64.NO_WRAP)
}
