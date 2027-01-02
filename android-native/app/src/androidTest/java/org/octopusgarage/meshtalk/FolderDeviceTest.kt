package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.MobileSession

class FolderDeviceTest {
    @Test fun sealedFolderStagesAndExportsInsideThePrivateAndroidProfile() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "folder-").toFile()
        val password = UUID.randomUUID().toString()
        try {
            val own = MobileSession.open(root.absolutePath, password, "Trip").use { phone ->
                val account = phone.identity().accountId
                phone.beginFolder(account, "Interrupted", 1u).use { upload ->
                    upload.folderEntry(listOf("notes.txt"), false, null)
                    upload.writeChunk(byteArrayOf(1))
                    upload.cancel()
                    assertTrue(runCatching { phone.submitFile(upload) }.isFailure)
                }
                assertTrue(phone.history(account, 5u).isEmpty())
                phone.beginFolder(account, "Trip", 3u).use { upload ->
                    upload.folderEntry(listOf("docs"), true, null)
                    upload.finishEntry()
                    upload.folderEntry(listOf("docs", "notes.txt"), false, null)
                    upload.writeChunk("hello from the phone".toByteArray())
                    upload.finishEntry()
                    upload.folderEntry(listOf("empty"), false, 0uL)
                    upload.finishEntry()
                    phone.submitFile(upload)
                }
                phone.lock()
                account
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                val row = phone.history(own, 5u).single()
                val file = checkNotNull(row.attachment)
                assertEquals("Trip.tar", file.name)
                assertEquals("application/x-mesh-talk-directory-tar", file.mime)
                assertTrue(file.encrypted)
                phone.exportFile(own, row.id).use { export ->
                    val content = export.readChunk()
                    assertEquals(file.size, content.size.toULong())
                    assertTrue(export.readChunk().isEmpty())
                    val archive = content.toString(Charsets.US_ASCII)
                    assertTrue(archive.contains("docs/notes.txt"))
                    assertTrue(archive.contains("hello from the phone"))
                    assertTrue(archive.contains("empty"))
                }
                phone.beginFolder(own, "Blank", 0u).use { phone.submitFile(it) }
                assertEquals(setOf("Trip.tar", "Blank.tar"),
                    phone.history(own, 5u).map { it.attachment?.name }.toSet())
                phone.lock()
            }
            assertFalse(root.walkTopDown().any { it.name == "notes.txt" || it.name == "Trip.tar" })
        } finally {
            root.deleteRecursively()
        }
    }
}
