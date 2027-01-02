package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.*
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import uniffi.mesh_talk_mobile.*

class DriveSharingDeviceTest {
    private val changes = object : MobileChanges {
        override fun changed() {}
        override fun devicesChanged() {}
        override fun filesChanged() {}
    }

    @Test fun twoProfilesPublishSaveRevokeAndReopenOverWifi() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("driveFixture") == "isolated")
        val runner = InstrumentationRegistry.getInstrumentation()
        val app = runner.targetContext.applicationContext as MeshTalkApplication
        val base = Files.createTempDirectory(app.noBackupFilesDir.toPath(), "drive-wifi-").toFile()
        val wifi = WifiDiscovery(app) {}
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
        val pass = UUID.randomUUID().toString()
        fun profile(name: String) = MobileSession.open(base.resolve(name).apply { mkdir() }.absolutePath, pass, name)
        val bytes = ByteArray(ATTACHMENT_CHUNK + 31) { (it % 243).toByte() }
        try {
            runner.runOnMainSync { wifi.start(); wifi.acquire() }
            profile("Source").use { sender ->
                profile("Reader").use { reader ->
                    val alice = sender.connect(changes)
                    val bob = reader.connect(changes)
                    sender.setInvisible(false)
                    reader.setInvisible(false)
                    sender.rescan()
                    reader.rescan()
                    sender.beginDriveImport("", "shared.txt", bytes.size.toULong()).use { upload ->
                        upload.writeChunk(bytes.copyOf(ATTACHMENT_CHUNK))
                        upload.writeChunk(bytes.copyOfRange(ATTACHMENT_CHUNK, bytes.size))
                        sender.storeDriveUpload(upload)
                    }
                    val io = Dispatchers.IO.limitedParallelism(1)
                    val from = DriveController(app, scope, io, { sender }, { alice })
                    val to = DriveController(app, scope, io, { reader }, { bob })
                    runBlocking {
                        withTimeout(45_000) {
                            while (sender.contactTargets(null).people.none { it.accountId == bob.accountId } ||
                                reader.drivePeers(0u).peers.none { it.device == alice.deviceId }) delay(120)
                        }
                        withContext(Dispatchers.Main) {
                            try {
                                share(from, to, alice, bob)
                            } finally {
                                from.close()
                                to.close()
                            }
                        }
                    }
                    assertTrue(sender.driveSharing())
                    sender.disconnect()
                    assertFalse(sender.driveSharing())
                    sender.lock()
                    reader.lock()
                }
            }
            MobileSession.open(base.resolve("Reader").absolutePath, pass, null).use { reader ->
                val copy = reader.drivePage("", "", 0u, false).items.single()
                assertEquals("shared.txt", copy.name)
                assertFalse(copy.shared)
                reader.exportDriveItem(copy.key()).use { rx ->
                    assertArrayEquals(bytes, rx.readChunk() + rx.readChunk())
                    assertEquals(0, rx.readChunk().size)
                }
                reader.lock()
            }
        } finally {
            scope.cancel()
            runner.runOnMainSync { wifi.close() }
            check(base.deleteRecursively())
        }
    }

    private suspend fun DriveController.idle() = withTimeout(45_000) {
        while (view?.busy == true) delay(20)
        checkNotNull(view).also { assertNull(it.error) }
    }

    private suspend fun share(from: DriveController, to: DriveController, alice: PhoneIdentity, bob: PhoneIdentity) {
        from.open()
        val file = checkNotNull(from.idle().page).items.single()
        from.sharing.details(file)
        assertFalse(from.idle().serving)
        from.sharing.readers(from.idle().pane as DrivePane.Details)
        val people = from.idle().pane as DrivePane.Readers
        val target = people.targets.single { it.id == bob.accountId }
        from.sharing.grant(file, target.id, 7)
        val grant = (from.idle().pane as DrivePane.Details).page.entries.single()
        assertEquals(target.id, grant.target)
        assertFalse(from.idle().serving)
        to.open()
        to.idle()
        to.sharing.network()
        val network = to.idle().pane as DrivePane.Network
        val peer = checkNotNull(network.peers).peers.single { it.device == alice.deviceId }
        suspend fun listed(): SharedDrivePage {
            to.sharing.remote(peer)
            return (to.idle().pane as DrivePane.Remote).page
        }
        assertTrue(listed().paused)
        from.sharing.serving(true)
        assertTrue(from.idle().serving)
        val offered = listed().files.single()
        to.sharing.remote(peer, save = offered)
        assertEquals(R.string.drive_saved, to.idle().notice)
        from.sharing.revoke(file, grant)
        assertFalse(checkNotNull(from.idle().page).items.single().shared)
        assertTrue(listed().files.isEmpty())
    }
}
