package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.Base64
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.PhoneIdentity

class StickerPackDeviceTest {
    @Test fun zippedArtworkOnlyInstallsForTheExpectedOwnerAfterReview() = runBlocking {
        val app = InstrumentationRegistry.getInstrumentation().targetContext.applicationContext as MeshTalkApplication
        val root = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "packs-").toFile()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val source = app.cameraFiles.create(CaptureKind.Photo)
        try {
            // Desktop fflate ZIP. One two-frame APNG, manifest ID pulse, label Example.
            source.file.writeBytes(Base64.getDecoder().decode("UEsDBBQAAAAIAAAAIVwiXjGpgQAAAKIAAAANAAAAbWFuaWZlc3QuanNvbi2MPQ7CMAyF7+K5Cu2anZ0dMbjFraI4P4oDQqq6cAsmrsgRcNRO1ve957fCnErACnbowN3BQn6wEHTgXWwo1U2eioonFXEpqhtMb3o1EQMpXo6Poypgr+u+VUmqBowjseL5hSFzq85OjwUXcCE5pUgmx6V5ZB5x8pr9vp83bLftD1BLAwQUAAAACAAAACFczdN5iZ0AAADfAAAADgAAAGltYWdlcy9vbmUucG5n6wzwc+flkuJiYGDg9fRwCQLSTCDMwQYki7bxqgApzgKPyGIgzQjG/qpHrgEZHInJIT5Q1YwtXYufAWmpNIgYCIBNgbJB2lgZGB5zzLYFsgU9XRxDKuYk/zh/4IN8i2QCD4P7Kfaf6ZF525GMANmFxYiK6sKXQLZIWopjCEgWaExCwo//8k0LeRjsL7H/vMZw0Bek2NPVz2WdU0ITAFBLAQIUABQAAAAIAAAAIVwiXjGpgQAAAKIAAAANAAAAAAAAAAAAAAAAAAAAAABtYW5pZmVzdC5qc29uUEsBAhQAFAAAAAgAAAAhXM3TeYmdAAAA3wAAAA4AAAAAAAAAAAAAAAAArAAAAGltYWdlcy9vbmUucG5nUEsFBgAAAAACAAIAdwAAAHUBAAAAAA=="))
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Packs").use { phone ->
                val original = phone.identity()
                val own = original.accountId
                var me: PhoneIdentity? = original
                val files = AttachmentController(app, scope, Dispatchers.IO.limitedParallelism(1),
                    { phone.takeIf { me != null } }, { me }) {}
                suspend fun idle() = withTimeout(30_000L) {
                    while (files.view?.busy == true) delay(20)
                }
                try {
                    withContext(Dispatchers.Main) {
                        fun choose() {
                            files.open(own, "Self")
                            files.showPacks()
                            files.pick(media = false, packPicker = true) {}
                            files.close()
                            me = null
                            files.receive(source.uri, packPicker = true)
                            assertNull(files.view)
                        }
                        choose()
                        me = original.copy(deviceId = "unrelated")
                        files.resumePicker()
                        assertNull(files.view)
                        me = original
                        files.resumePicker()
                        assertTrue(files.availableForShare)
                        choose()
                        me = original
                        files.resumePicker()
                        idle()
                        val pack = checkNotNull(files.view?.pack)
                        assertTrue(pack.review)
                        assertEquals("pulse", pack.info.id)
                        assertTrue(checkNotNull(files.stickers.packPage(0)).items.isEmpty())
                        // The document provider can replace the ZIP after review.
                        source.file.writeBytes(byteArrayOf(1, 2, 3))
                        files.applyPack(pack)
                        idle()
                        assertNull(files.view?.error)
                        assertEquals("Pulse", checkNotNull(files.stickers.packPage(0)).items.single().name)
                        files.openPack("pulse")
                        idle()
                        val installed = checkNotNull(files.view?.pack)
                        assertFalse(installed.review)
                        val preview = checkNotNull(files.stickers.preview(installed, 0u))
                        assertEquals("Example", preview.card.label)
                        files.sendPackSticker(checkNotNull(files.view).target, installed, 0u)
                        idle()
                        assertEquals(R.string.file_queued, files.view?.result)
                        files.close()
                        files.open(own, "Self")
                        files.showPacks()
                        files.openPack("pulse")
                        idle()
                        files.applyPack(checkNotNull(files.view?.pack))
                        idle()
                        assertTrue(checkNotNull(files.stickers.packPage(0)).items.isEmpty())
                        files.pick(media = false, packPicker = true) {}
                        files.receive(source.uri, packPicker = true)
                        idle()
                        assertEquals(R.string.pack_error, files.view?.error)
                    }
                    assertEquals("Example", phone.history(own, 2u).single().attachment?.sticker?.label)
                } finally {
                    withContext(Dispatchers.Main) { files.clear() }
                    phone.lock()
                }
            }
        } finally {
            scope.cancel()
            app.cameraFiles.discard(source)
            root.deleteRecursively()
        }
        Unit
    }
}
