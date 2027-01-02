package org.octopusgarage.meshtalk

import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.core.content.FileProvider
import java.io.File
import java.util.UUID
import kotlinx.coroutines.*

// FileProvider exposes only the dedicated camera directory. A camera gets
// temporary access to one fresh URI, never the profile or a provider path.
class CameraOutputProvider : FileProvider()

internal enum class CaptureKind(val media: Boolean, val limit: Long, val filename: String) {
    Photo(true, MAX_ATTACHMENT_BYTES, "photo.jpg"),
    Video(false, MAX_ATTACHMENT_BYTES, "video.mp4");

    fun newName() = "capture-" + UUID.randomUUID() + "." + filename.substringAfterLast('.')
    fun accepts(saved: Boolean, bytes: Long) = saved && bytes in 1..limit
}

private val cameraName = Regex("capture-[a-f0-9]{8}(-[a-f0-9]{4}){3}-[a-f0-9]{12}\\.(jpg|mp4)")
internal fun cameraOutputName(name: String) = cameraName.matches(name)

internal fun AttachmentView.canCapture(request: AttachmentTarget) =
    target === request && !busy && !receiving && !selected && result == null &&
        target.imageProtection == null && protection == null && sharingAs == null

internal data class CameraOutput(val uri: Uri, val kind: CaptureKind, val file: File)

// Application-owned cleanup outlives the Activity, pending picker and
// participant. No disk or permission-manager call runs on the UI thread.
internal class CameraFiles(private val app: Context) {
    private val disk = Dispatchers.IO.limitedParallelism(1)
    private val owner = CoroutineScope(SupervisorJob() + disk)
    private val folder get() = File(app.cacheDir, "camera-output")
    private val startup = owner.launch {
        // An Activity result after process death has no originating account.
        folder.listFiles()?.forEach { file ->
            if (cameraOutputName(file.name) && file.isFile) file.delete()
        }
    }

    suspend fun create(kind: CaptureKind): CameraOutput = withContext(disk) {
        startup.join()
        val dir = folder
        check(dir.isDirectory || dir.mkdir())
        val output = File(dir, kind.newName())
        check(output.createNewFile())
        try {
            val uri = FileProvider.getUriForFile(app, app.packageName + ".camera", output)
            CameraOutput(uri, kind, output)
        } catch (error: Exception) {
            output.delete()
            throw error
        }
    }

    private fun revoke(output: CameraOutput) {
        app.revokeUriPermission(output.uri,
            Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION)
    }

    fun discard(output: CameraOutput) = owner.launch {
        runCatching { revoke(output) }
        output.file.delete()
    }

    // A success result can still leave an empty, truncated or oversized
    // file. Keep the exact byte count for the ordinary upload check.
    fun finish(output: CameraOutput): Deferred<Long?> = owner.async {
        try {
            revoke(output)
            val file = output.file
            val size = file.length()
            if (!output.kind.accepts(true, size) || !validHeader(output)) {
                file.delete()
                null
            } else size
        } catch (_: Exception) {
            output.file.delete()
            null
        }
    }

    private fun validHeader(output: CameraOutput): Boolean = when (output.kind) {
        CaptureKind.Photo -> {
            val info = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeFile(output.file.path, info)
            info.outWidth > 0 && info.outHeight > 0 && info.outMimeType == "image/jpeg"
        }
        CaptureKind.Video -> output.file.inputStream().use { input ->
            val header = ByteArray(12)
            input.read(header) == header.size &&
                header.decodeToString(4, 8) == "ftyp" &&
                header.decodeToString(8, 12) in listOf("mp41", "mp42", "isom", "iso2", "avc1", "M4V ")
        }
    }
}
