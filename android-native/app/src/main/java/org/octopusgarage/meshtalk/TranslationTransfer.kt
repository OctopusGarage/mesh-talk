package org.octopusgarage.meshtalk

import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection

private const val MAX_REPLY_BYTES = 256 * 1024

// Caller owns the fixed HTTPS endpoint and cancellation. No implicit
// authentication, redirects, disk cache, delayed retries or second service.
internal suspend fun translationPost(
    connection: HttpURLConnection, payload: ByteArray, contentType: String,
    authorize: suspend () -> Boolean = { true }, active: () -> Boolean,
): ByteArray? {
    try {
        connection.apply {
            instanceFollowRedirects = false
            useCaches = false
            connectTimeout = 5_000
            readTimeout = 15_000
            requestMethod = "POST"
            doOutput = true
            setFixedLengthStreamingMode(payload.size)
            // Identify this app without the system default's device model and build fingerprint.
            setRequestProperty("User-Agent", "MeshTalk")
            setRequestProperty("Content-Type", contentType)
            setRequestProperty("Accept", "application/json")
            setRequestProperty("Cache-Control", "no-store")
        }
        if (!active()) return null
        connection.outputStream.use { stream ->
            if (!active() || !authorize() || !active()) return null
            stream.write(payload)
        }
        if (!active() || connection.responseCode != 200 || connection.contentLengthLong > MAX_REPLY_BYTES) return null
        val bytes = ByteArrayOutputStream()
        val buffer = ByteArray(8192)
        connection.inputStream.use { input ->
            while (active()) {
                val read = input.read(buffer)
                if (read == -1) return bytes.toByteArray().takeIf { active() }
                if (read <= 0 || read > MAX_REPLY_BYTES - bytes.size()) return null
                bytes.write(buffer, 0, read)
            }
        }
        return null
    } finally {
        connection.disconnect()
    }
}
