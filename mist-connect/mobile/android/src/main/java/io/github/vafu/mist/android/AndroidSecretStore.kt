package io.github.vafu.mist.android

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import io.github.vafu.mist.sdk.SecretStore
import io.github.vafu.mist.sdk.SecretStoreException
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * [SecretStore] backed by a non-exportable Android Keystore AES-GCM key.
 *
 * Each secret is encrypted with a fresh IV and stored as ciphertext + IV in
 * app-private SharedPreferences. The Keystore key is namespaced by the
 * Mist secret namespace so separate application configs stay isolated.
 *
 * Any Keystore or storage failure throws [SecretStoreException.Failed]; the
 * Rust runtime wraps this store with its SQLite fallback store, so missing or
 * unavailable Keystore entries transparently use the fallback.
 */
internal class AndroidSecretStore(
    context: Context,
    namespace: String,
) : SecretStore {
    private val prefs =
        context.applicationContext.getSharedPreferences("mist-secrets-$namespace", Context.MODE_PRIVATE)
    private val keyAlias = "mist-secrets-$namespace"
    private val keyStore =
        KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }

    @Synchronized
    private fun secretKey(): SecretKey {
        val existing = keyStore.getKey(keyAlias, null) as? SecretKey
        if (existing != null) {
            return existing
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(
                keyAlias,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(KEY_BITS)
                .setRandomizedEncryptionRequired(true)
                .build(),
        )
        return generator.generateKey()
    }

    override fun get(key: String): ByteArray? {
        val encoded = prefs.getString(key, null) ?: return null
        return try {
            val combined = Base64.decode(encoded, Base64.NO_WRAP)
            if (combined.size <= IV_BYTES) {
                throw IllegalArgumentException("stored secret is truncated")
            }
            val iv = combined.copyOfRange(0, IV_BYTES)
            val ciphertext = combined.copyOfRange(IV_BYTES, combined.size)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, secretKey(), GCMParameterSpec(TAG_BITS, iv))
            cipher.doFinal(ciphertext)
        } catch (error: Exception) {
            throw SecretStoreException.Failed(
                "Android Keystore read failed for '$key': ${error.message ?: error.javaClass.name}",
            )
        }
    }

    override fun set(key: String, value: ByteArray) {
        try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, secretKey())
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(value)
            val combined = iv + ciphertext
            val encoded = Base64.encodeToString(combined, Base64.NO_WRAP)
            if (!prefs.edit().putString(key, encoded).commit()) {
                throw IllegalStateException("SharedPreferences commit failed")
            }
        } catch (error: Exception) {
            throw SecretStoreException.Failed(
                "Android Keystore write failed for '$key': ${error.message ?: error.javaClass.name}",
            )
        }
    }

    override fun delete(key: String) {
        try {
            if (!prefs.edit().remove(key).commit()) {
                throw IllegalStateException("SharedPreferences commit failed")
            }
        } catch (error: Exception) {
            throw SecretStoreException.Failed(
                "Android Keystore delete failed for '$key': ${error.message ?: error.javaClass.name}",
            )
        }
    }

    private companion object {
        const val ANDROID_KEYSTORE = "AndroidKeyStore"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val KEY_BITS = 256
        const val IV_BYTES = 12
        const val TAG_BITS = 128
    }
}
