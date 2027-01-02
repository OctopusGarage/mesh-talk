package org.octopusgarage.meshtalk

import android.content.ContentResolver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Matrix
import android.media.ExifInterface
import android.net.Uri
import android.util.Base64
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.ensureActive
import kotlin.coroutines.coroutineContext

// A transient picker grant never becomes an account document. Read once,
// cap compressed and decoded data, apply orientation, then discard metadata.
internal object AvatarImage {
    private const val MAX_SOURCE = 8 * 1024 * 1024
    private const val MAX_URL = 48 * 1024
    private const val MAX_SIDE = 256
    private const val JPEG = "data:image/jpeg;base64,"

    suspend fun read(resolver: ContentResolver, uri: Uri, maxUrl: Int = MAX_URL): String =
        encode(readBytes(resolver, uri, MAX_SOURCE), maxUrl)

    suspend fun readBytes(resolver: ContentResolver, uri: Uri, limit: Int): ByteArray {
        require(uri.scheme == ContentResolver.SCHEME_CONTENT && limit in 1..MAX_SOURCE)
        val bytes = checkNotNull(resolver.openInputStream(uri)).use { input ->
            val output = ByteArrayOutputStream()
            val buffer = ByteArray(32 * 1024)
            while (true) {
                coroutineContext.ensureActive()
                val count = input.read(buffer)
                if (count < 0) break
                require(count > 0 && output.size() + count <= limit)
                output.write(buffer, 0, count)
            }
            output.toByteArray()
        }
        coroutineContext.ensureActive()
        return bytes
    }

    fun stickerThumbnail(bytes: ByteArray) = preview(bytes, MAX_STICKER_BYTES.toInt(), 192)

    fun photoBitmap(bytes: ByteArray): Bitmap = preview(bytes, MAX_SOURCE, 1536)

    fun readQr(bytes: ByteArray): String? {
        val image = photoBitmap(bytes)
        return try {
            val width = image.width
            val height = image.height
            require(width in 1..1536 && height in 1..1536)
            val pixels = IntArray(width * height)
            image.getPixels(pixels, 0, width, 0, 0, width, height)
            decodeImageQr(width, height, pixels)
        } finally {
            image.recycle()
        }
    }

    private fun sampled(bytes: ByteArray, side: Int = 2 * MAX_SIDE): Bitmap {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
        require(options.outWidth in 1..16384 && options.outHeight in 1..16384)
        options.inJustDecodeBounds = false
        options.inSampleSize = 1
        while (maxOf(options.outWidth, options.outHeight) > side * options.inSampleSize) {
            options.inSampleSize *= 2
        }
        return checkNotNull(BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options))
    }

    private fun rotation(bytes: ByteArray): Matrix {
        val direction = try {
            ExifInterface(bytes.inputStream()).getAttributeInt(ExifInterface.TAG_ORIENTATION, 1)
        } catch (_: java.io.IOException) {
            ExifInterface.ORIENTATION_NORMAL
        }
        return Matrix().apply {
            when (direction) {
                ExifInterface.ORIENTATION_FLIP_HORIZONTAL -> setScale(-1f, 1f)
                ExifInterface.ORIENTATION_ROTATE_180 -> setRotate(180f)
                ExifInterface.ORIENTATION_FLIP_VERTICAL -> setScale(1f, -1f)
                ExifInterface.ORIENTATION_TRANSPOSE -> { setRotate(90f); postScale(-1f, 1f) }
                ExifInterface.ORIENTATION_ROTATE_90 -> setRotate(90f)
                ExifInterface.ORIENTATION_TRANSVERSE -> { setRotate(270f); postScale(-1f, 1f) }
                ExifInterface.ORIENTATION_ROTATE_270 -> setRotate(270f)
            }
        }
    }

    fun preview(bytes: ByteArray) = preview(bytes, MAX_SOURCE)

    // Core verifies the protected inline image and its 16 MiB bound.
    // Decode to the same sampled dimensions as an ordinary preview.
    fun protectedPreview(bytes: ByteArray) = preview(bytes, 16 * 1024 * 1024)

    private fun preview(bytes: ByteArray, limit: Int, side: Int = 2 * MAX_SIDE): Bitmap {
        require(bytes.size in 1..limit)
        val source = sampled(bytes, side)
        val image = Bitmap.createBitmap(source, 0, 0, source.width, source.height, rotation(bytes), true)
        if (image !== source) source.recycle()
        return image
    }

    fun encode(bytes: ByteArray, maxUrl: Int = MAX_URL): String {
        require(maxUrl in 1..MAX_URL)
        require(bytes.size in 1..MAX_SOURCE)
        val source = sampled(bytes)
        try {
            val side = minOf(source.width, source.height)
            val orientation = rotation(bytes)
            for (edge in listOf(MAX_SIDE, 160, 96)) {
                val scale = minOf(1f, edge.toFloat() / side)
                val transform = Matrix(orientation).apply { postScale(scale, scale) }
                val image = Bitmap.createBitmap(
                    source, (source.width - side) / 2, (source.height - side) / 2,
                    side, side, transform, true,
                )
                try {
                    val stream = ByteArrayOutputStream()
                    check(image.compress(Bitmap.CompressFormat.JPEG, 86, stream))
                    val url = JPEG + Base64.encodeToString(stream.toByteArray(), Base64.NO_WRAP)
                    if (url.length <= maxUrl) return url
                } finally {
                    if (image !== source) image.recycle()
                }
            }
            error("Photo exceeds the account profile limit")
        } finally { source.recycle() }
    }

    fun decode(url: String): Bitmap? {
        if (url.length > 1024 * 1024) return null
        if (url.substringBefore(";base64,") !in setOf("data:image/png", "data:image/jpeg", "data:image/gif", "data:image/webp")) {
            return null
        }
        return try {
            sampled(Base64.decode(url.substringAfter(";base64,"), Base64.DEFAULT))
        } catch (_: RuntimeException) { null }
    }
}
