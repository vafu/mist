package io.github.vafu.mist.kmp.android

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import io.github.vafu.mist.sdk.SecretStore
import io.github.vafu.mist.sdk.SecretStoreException
import java.io.IOException
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.KeyStoreException
import java.security.ProviderException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * [SecretStore] backed by a non-exportable Android Keystore AES-GCM key.
 *
 * Each secret is encrypted with a fresh IV and stored as ciphertext + IV in
 * app-private SharedPreferences. The Keystore key is namespaced by the Mist
 * secret namespace so separate application configs stay isolated.
 *
 * Keystore availability/provider failures throw `Unavailable` so the Rust
 * fallback store can use SQLite; malformed/undecryptable entries throw
 * `Corrupt` and must not silently rotate identity; unexpected commit failures
 * throw `Failed`.
 */
public class AndroidKeystoreSecretStore public constructor(
    context: Context,
    namespace: String,
) : SecretStore {
    private val prefs =
        context.applicationContext.getSharedPreferences(
            "mist-secrets-$namespace",
            Context.MODE_PRIVATE,
        )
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

    public override fun get(key: String): ByteArray? {
        val encoded = prefs.getString(key, null) ?: return null
        val combined = try {
            Base64.decode(encoded, Base64.NO_WRAP)
        } catch (error: Exception) {
            throw SecretStoreException.Corrupt(
                "stored secret '$key' is not valid base64: ${error.message ?: error.javaClass.name}",
            )
        }
        if (combined.size <= IV_BYTES) {
            throw SecretStoreException.Corrupt("stored secret '$key' is truncated")
        }
        val key = try {
            secretKey()
        } catch (error: Exception) {
            throw keystoreError("read", key, error)
        }
        return try {
            val iv = combined.copyOfRange(0, IV_BYTES)
            val ciphertext = combined.copyOfRange(IV_BYTES, combined.size)
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, iv))
            cipher.doFinal(ciphertext)
        } catch (error: Exception) {
            throw SecretStoreException.Corrupt(
                "stored secret '$key' cannot be decrypted: ${error.message ?: error.javaClass.name}",
            )
        }
    }

    private fun keystoreError(
        operation: String,
        key: String,
        error: Exception,
    ): SecretStoreException =
        when (error) {
            is KeyPermanentlyInvalidatedException -> SecretStoreException.Corrupt(
                "Android Keystore key is permanently invalidated during $operation of '$key': ${error.message ?: error.javaClass.name}",
            )
            is IOException, is KeyStoreException, is ProviderException -> SecretStoreException.Unavailable(
                "Android Keystore unavailable during $operation of '$key': ${error.message ?: error.javaClass.name}",
            )
            else -> SecretStoreException.Failed(
                "Android Keystore $operation failed for '$key': ${error.message ?: error.javaClass.name}",
            )
        }

    public override fun set(key: String, value: ByteArray) {
        val keyObj = try {
            secretKey()
        } catch (error: Exception) {
            throw keystoreError("write", key, error)
        }
        val encoded = try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, keyObj)
            val iv = cipher.iv
            val ciphertext = cipher.doFinal(value)
            Base64.encodeToString(iv + ciphertext, Base64.NO_WRAP)
        } catch (error: GeneralSecurityException) {
            throw SecretStoreException.Failed(
                "Android Keystore write failed for '$key': ${error.message ?: error.javaClass.name}",
            )
        }
        if (!prefs.edit().putString(key, encoded).commit()) {
            throw SecretStoreException.Failed("SharedPreferences commit failed for '$key'")
        }
    }

    public override fun delete(key: String) {
        if (!prefs.edit().remove(key).commit()) {
            throw SecretStoreException.Failed("SharedPreferences commit failed for '$key'")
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
