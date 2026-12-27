package org.octopusgarage.meshtalk

import java.io.ByteArrayInputStream
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test

class ArchiveTransferTest {
    @Test fun savingAnArchiveRequiresTheSeparateKeyAndFreshCredentials() {
        val form = ArchiveForm(ArchiveChoice.Export, key = "12345678-0000bbbb")
        assertFalse(form.canExport("alice", "password", "bbbb", true))
        assertFalse(form.canExport("alice", "password", "0000bbbb", false))
        assertFalse(form.canExport("", "password", "0000bbbb", true))
        assertTrue(form.canExport("alice", "password", "0000BBBB", true))
        assertTrue(form.copy(choice = ArchiveChoice.Legacy).canExport("", "password", "0000bbbb", true))
        assertFalse(form.copy(choice = ArchiveChoice.Restore).canExport("alice", "password", "0000bbbb", true))
        assertFalse(form.copy(busy = true).canExport("alice", "password", "0000bbbb", true))
        assertFalse(form.copy(key = "").canExport("alice", "password", "", true))
    }

    @Test fun anExportNeedsTheExactProviderBytesEvenWithShortReads() = runBlocking {
        val expected = ByteArray(512) { it.toByte() }
        suspend fun matches(actual: ByteArray): Boolean {
            val input = object : ByteArrayInputStream(actual) {
                override fun read(bytes: ByteArray, offset: Int, length: Int) =
                    super.read(bytes, offset, minOf(7, length))
            }
            val chunks = expected.asList().chunked(101).map { it.toByteArray() }.iterator()
            return verifyArchiveCopy(input) { if (chunks.hasNext()) chunks.next() else byteArrayOf() }
        }
        assertTrue(matches(expected))
        assertFalse(matches(expected.copyOf(expected.size - 1)))
        assertFalse(matches(expected + byteArrayOf(1)))
        assertFalse(matches(expected.copyOf().also { it[255] = 0 }))
    }
}
