package org.octopusgarage.meshtalk

import android.graphics.Bitmap
import androidx.test.platform.app.InstrumentationRegistry
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import java.io.ByteArrayOutputStream
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class ImageQrDeviceTest {
    @Test fun recognitionIsExplicitAndLeavesNoResultOnANewCard() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "image-qr-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val url = "https://example.invalid/never-open"
        try {
            val code = QRCodeWriter().encode(url, BarcodeFormat.QR_CODE, 600, 600)
            val pixels = IntArray(600 * 600) { if (code[it % 600, it / 600]) 0xff000000.toInt() else -1 }
            val image = Bitmap.createBitmap(pixels, 600, 600, Bitmap.Config.ARGB_8888)
            val bytes = ByteArrayOutputStream().use {
                try {
                    check(image.compress(Bitmap.CompressFormat.PNG, 100, it))
                    it.toByteArray()
                } finally {
                    image.recycle()
                }
            }
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Codes").use { phone ->
                val me = phone.identity()
                phone.beginFile(me.accountId, "scan.png", true).use {
                    it.writeChunk(bytes)
                    phone.submitFile(it)
                }
                val row = phone.history(me.accountId, 1u).single()
                withContext(Dispatchers.Main) {
                    val files = AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1), { phone }, { me }) {}
                    suspend fun ready() = withTimeout(45_000L) {
                        // This controller test has no Compose frame clock.
                        while (files.view?.let { it.busy || it.status == null && it.error == null } == true) delay(20)
                        assertNull(files.view?.error)
                        assertTrue(files.view?.status?.ready == true)
                    }
                    try {
                        files.open(me.accountId, "Codes", row)
                        ready()
                        files.preview()
                        ready()
                        assertNotNull(files.view?.preview)
                        assertNull(files.view?.qrText)
                        files.readQr()
                        ready()
                        assertEquals(url, files.view?.qrText)
                        files.close()
                        files.open(me.accountId, "Codes", row)
                        ready()
                        assertNull(files.view?.qrText)
                        assertNull(files.view?.preview)
                    } finally {
                        files.clear()
                    }
                }
                phone.lock()
            }
        } finally {
            scope.cancel()
            root.deleteRecursively()
        }
    }
}
