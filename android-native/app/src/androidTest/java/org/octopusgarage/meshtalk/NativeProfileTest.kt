package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.AppearanceField
import uniffi.mesh_talk_mobile.MobileEnrollment
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.SyncOption
import uniffi.mesh_talk_mobile.localProfiles

class NativeProfileTest {
    @Test fun privateAppearanceAndProfileSurviveLockWithNoNetwork() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "edits-").toFile()
        val password = UUID.randomUUID().toString()
        try {
            val saved = MobileSession.register(root.absolutePath, "alice", password, "Alice").use { phone ->
                val current = phone.myProfile()
                val image = android.graphics.Bitmap.createBitmap(320, 400, android.graphics.Bitmap.Config.ARGB_8888)
                image.eraseColor(android.graphics.Color.CYAN)
                val photo = java.io.ByteArrayOutputStream().use { stream ->
                    check(image.compress(android.graphics.Bitmap.CompressFormat.PNG, 100, stream))
                    image.recycle()
                    AvatarImage.encode(stream.toByteArray())
                }
                assertTrue(photo.startsWith("data:image/jpeg;base64,"))
                assertTrue(photo.length <= 48 * 1024)
                checkNotNull(AvatarImage.decode(photo)).also { bitmap ->
                    assertEquals(bitmap.width, bitmap.height)
                    assertTrue(bitmap.width in 1..256)
                    bitmap.recycle()
                }
                assertNull(AvatarImage.decode("data:image/svg+xml;base64,PHN2Zz4="))
                val edited = phone.saveMyProfile(current.copy(displayName = "  小雨  ", bio = "Hello", avatar = photo))
                assertEquals("小雨", phone.identity().displayName)
                assertThrows(MobileException.Conflict::class.java) { phone.saveMyProfile(current) }
                phone.setAppearance(current.accountId, AppearanceField.THEME, "oled")
                phone.setAppearance(current.accountId, AppearanceField.LANGUAGE, "zh-Hans")
                phone.lock()
                edited
            }
            MobileSession.signIn(root.absolutePath, "alice", password, null).use { phone ->
                assertEquals(saved, phone.myProfile())
                assertEquals("oled", phone.appearance().theme)
                assertEquals("zh-Hans", phone.appearance().language)
                assertNull(phone.saveMyProfile(saved.copy(avatar = null)).avatar)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun changingSyncAndDeviceNameOfflineSurvivesReopen() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "sync-").toFile()
        val password = UUID.randomUUID().toString()
        try {
            val original = MobileSession.open(root.absolutePath, password, "Alice").use { phone ->
                val me = phone.identity()
                assertThrows(MobileException.Network::class.java) { phone.switchSources() }
                assertThrows(MobileException.Network::class.java) {
                    phone.prepareAccountSwitch("11".repeat(16), "22".repeat(16)).close()
                }
                assertEquals(me, phone.identity())
                assertThrows(MobileException.InvalidInput::class.java) {
                    phone.renameDevice("界".repeat(43), true)
                }
                phone.renameDevice("  Travel  ", false)
                phone.setSyncCategory(SyncOption.HISTORY, false)
                phone.setSyncCategory(SyncOption.ATTACHMENTS, true)
                phone.setSyncCategory(SyncOption.PROFILE, false)
                phone.setSyncCategory(SyncOption.APPEARANCE, true)
                phone.setSyncCategory(SyncOption.CONTACTS, true)
                phone.lock()
                assertThrows(MobileException.Locked::class.java) { phone.renameDevice("Old", true) }
                me
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                val state = phone.deviceOverview()
                val ready = DevicesView(overview = state)
                assertTrue(ready.editable)
                assertFalse(DevicesView().editable)
                assertFalse(ready.copy(saving = true).editable)
                assertFalse(ready.copy(preparing = true).editable)
                assertFalse(ready.copy(code = "pending").editable)
                assertFalse(ready.copy(overview = state.copy(invitationActive = true)).editable)
                assertEquals("Travel", state.deviceLabel)
                assertFalse(state.shareLabel || state.profileEnabled || state.historyEnabled)
                assertTrue(state.appearanceEnabled && state.attachmentsEnabled && state.contactsEnabled)
                assertEquals(original, phone.identity())
                phone.renameDevice("", true)
                assertEquals("", phone.deviceOverview().deviceLabel)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun switchingReleasesThePreviousSessionAndPreservesItsPrivateDraft() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "switch-").toFile()
        val path = root.absolutePath
        val first = UUID.randomUUID().toString()
        val second = UUID.randomUUID().toString()
        val peer = "65".repeat(16)
        try {
            assertFalse(localProfiles(path).named)
            val original = MobileSession.open(path, first, "Original").use { phone ->
                phone.saveDraft(peer, "Original draft", null)
                val id = phone.identity()
                assertThrows(MobileException.Busy::class.java) {
                    MobileSession.register(path, "second", second, "Second").close()
                }
                phone.lock()
                assertThrows(MobileException.Locked::class.java) { phone.inbox() }
                id
            }
            assertTrue(localProfiles(path).legacy)
            MobileEnrollment.beginAdditional(path).use { it.cancel() }
            val other = MobileSession.register(path, "second", second, "Second").use { phone ->
                assertTrue(phone.draft(peer).text.isEmpty())
                val id = phone.identity()
                phone.lock()
                id
            }
            assertNotEquals(original.accountId, other.accountId)
            assertTrue(localProfiles(path).let { it.named && it.legacy })
            assertThrows(MobileException.AccountExists::class.java) {
                MobileSession.register(path, "second", first, "Collision").close()
            }
            MobileSession.open(path, first, null).use { phone ->
                assertEquals(original, phone.identity())
                assertEquals("Original draft", phone.draft(peer).text)
                phone.lock()
            }
            MobileSession.signIn(path, "second", second, null).use { phone ->
                assertEquals(other, phone.identity())
                assertTrue(phone.draft(peer).text.isEmpty())
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun enrollmentCannotReplaceNamedAccountAndSignInIsOffline() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "named-").toFile()
        val password = UUID.randomUUID().toString()
        val alias = "phone_owner"
        try {
            MobileEnrollment.begin(root.absolutePath).use { attempt ->
                attempt.cancel()
                assertThrows(MobileException.Locked::class.java) { attempt.scan() }
            }
            assertTrue(root.listFiles()!!.isEmpty())
            val original = MobileSession.register(root.absolutePath, alias, password, "My phone").use { phone ->
                val me = phone.identity()
                assertEquals(alias, me.loginName)
                assertTrue(phone.deviceOverview().siblings.isEmpty())
                phone.lock()
                me
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileEnrollment.begin(root.absolutePath).close()
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.open(root.absolutePath, password, null).close()
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.signIn(root.absolutePath, "wrong", password, null).close()
            }
            MobileSession.signIn(root.absolutePath, alias, password, null).use { phone ->
                assertEquals(original, phone.identity())
                assertFalse(phone.identity().connected)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun encryptedProfileSurvivesClosingTheNativeSession() {
        // Never open, replace or remove the user's installed profile.
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "binding-").toFile()
        val password = UUID.randomUUID().toString()
        val account = "12".repeat(16)
        try {
            val original = MobileSession.open(root.absolutePath, password, "Phone").use { phone ->
                val me = phone.identity()
                assertFalse(me.connected)
                phone.saveDraft(account, "offline draft", null)
                assertTrue(phone.inbox().people.single { it.accountId == account }.hasDraft)
                phone.lock()
                me
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.open(root.absolutePath, "incorrect password", null).close()
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                assertEquals(original, phone.identity())
                assertEquals("offline draft", phone.draft(account).text)
                phone.saveDraft(account, "", null)
                assertTrue(phone.draft(account).text.isEmpty())
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
