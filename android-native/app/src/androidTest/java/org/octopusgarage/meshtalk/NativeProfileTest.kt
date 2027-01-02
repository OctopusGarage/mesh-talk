package org.octopusgarage.meshtalk

import androidx.test.platform.app.InstrumentationRegistry
import java.nio.file.Files
import java.util.UUID
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.AppearanceField
import uniffi.mesh_talk_mobile.ContactChange
import uniffi.mesh_talk_mobile.ForwardSelection
import uniffi.mesh_talk_mobile.MobileEnrollment
import uniffi.mesh_talk_mobile.MobileException
import uniffi.mesh_talk_mobile.MobileSession
import uniffi.mesh_talk_mobile.Protection
import uniffi.mesh_talk_mobile.SyncOption
import uniffi.mesh_talk_mobile.TemporaryRule
import uniffi.mesh_talk_mobile.localProfiles

class NativeProfileTest {
    @Test fun googleTranslatesOnlyTheSyntheticSampleWhenRequested() {
        org.junit.Assume.assumeTrue(
            InstrumentationRegistry.getArguments().getString("googleSample") == "synthetic",
        )
        val service = PhoneTranslationService(InstrumentationRegistry.getInstrumentation().targetContext)
        val sample = "Hello world"
        val source = TranslationSource(sample, { true }, { sample })
        kotlinx.coroutines.runBlocking(kotlinx.coroutines.Dispatchers.Main) {
            val pair = service.languages(TranslationMethod.Google).single { it.target == "zh-CN" }
            val text = service.translate(source, TranslationMethod.Google, pair)
            assertTrue(text?.contains("世界") == true)
        }
    }

    @Test fun translationConfirmsTheVisibleRowAndFailsAfterClearOrAccountChange() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val root = Files.createTempDirectory(context.noBackupFilesDir.toPath(), "translate-").toFile()
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Private").use { phone ->
                val own = phone.identity().accountId
                phone.send(own, "Hello & goodbye", null, "7f".repeat(32))
                val page = phone.messageWindow(own, null)
                val row = page.messages.single()
                val timeline = Timeline(window = page)
                val access = MessageAccess(kotlinx.coroutines.Dispatchers.IO, { phone }, {})
                var generation = 1L
                val draft = Composer("Original", row.id)
                val translation = ChatTranslations(access, { timeline }, { draft }, { generation })
                val source = checkNotNull(translation.message(own, row))
                val editing = checkNotNull(translation.draft(own, draft) { fail("automatic edit") })
                assertFalse(row.copy(recalled = true).translatable())
                assertFalse(row.copy(protection = Protection.CLICK).translatable())
                assertFalse(row.copy(expiresInMs = 1000uL).translatable())
                assertFalse(draft.protect(Protection.CLICK).translatable())
                assertFalse(draft.submit().translatable())
                val request = uniffi.mesh_talk_mobile.googleTranslationPost(source.text, "zh-Hant")
                assertTrue(request.body.decodeToString().contains("q=Hello+%26+goodbye"))
                assertTrue(request.body.decodeToString().contains("tl=zh-TW"))
                val reply = """{"sentences":[{"trans":"Hola "},{"trans":"y adiós"}]}"""
                assertEquals("Hola y adiós", uniffi.mesh_talk_mobile.googleTranslationText(reply.toByteArray(), row.text))
                kotlinx.coroutines.runBlocking {
                    assertTrue(source.confirm())
                    assertTrue(editing.confirm())
                    phone.clearLocalHistory(own, page.historyRevision, row.id)
                    // Keep the stale visible timeline to exercise the Rust re-read.
                    assertFalse(source.confirm())
                    generation++
                    assertFalse(editing.confirm())
                    val device = PhoneTranslationService(context)
                    val pairs = device.languages(TranslationMethod.Device)
                    assertTrue(pairs.all { it.source.isNotBlank() && it.target.isNotBlank() })
                }
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun protectedDraftReopensAndSendsOnceWithoutAnOrdinaryPreview() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "protected-").toFile()
        val password = UUID.randomUUID().toString()
        try {
            val mode = Protection.AUTHENTICATE
            val own = MobileSession.open(root.absolutePath, password, "Notes").use { phone ->
                val account = phone.identity().accountId
                Composer("On my phone", protection = mode).persist(phone, account)
                assertNull(phone.inboxPage(false, null, account).selected?.draftPreview)
                phone.lock()
                account
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                val draft = Composer.open(phone.draft(own), phone.pendingSend(own))
                assertEquals(mode, draft.protection)
                val request = draft.submit()
                fun submit() = phone.sendProtected(own, request.text, request.replyTo,
                    checkNotNull(request.requestId), request.expiresAtMs, checkNotNull(request.protection))
                val id = submit()
                assertEquals(id, submit())
                assertNull(phone.pendingSend(own))
                assertEquals("", phone.draft(own).text)
                val row = phone.history(own, 4u).single()
                assertEquals("", row.text)
                assertEquals(mode, row.protection)
                assertFalse(row.translatable())
                assertThrows(MobileException.Profile::class.java) { phone.revealMessage(own, id, null) }
                assertEquals("On my phone", phone.revealMessage(own, id, password).body.decodeToString())
                val png = android.util.Base64.decode(
                    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==",
                    android.util.Base64.DEFAULT,
                )
                phone.beginProtectedImage(own, "sample.png", Protection.CLICK).use { upload ->
                    upload.writeChunk(png)
                    phone.submitFile(upload)
                }
                val photo = phone.history(own, 2u).single { it.protection == Protection.CLICK }
                assertNull(photo.attachment)
                val revealed = phone.revealMessage(own, photo.id, null)
                assertTrue(revealed.image)
                assertArrayEquals(png, revealed.body)
                val bitmap = AvatarImage.protectedPreview(revealed.body)
                assertEquals(1, bitmap.width)
                assertEquals(1, bitmap.height)
                bitmap.recycle()
                assertThrows(MobileException.Profile::class.java) { phone.revealMessage(own, id, null) }
                val page = phone.messageWindow(own, null)
                val end = page.messages.last().id
                assertThrows(MobileException.Conflict::class.java) {
                    phone.clearLocalHistory(own, page.historyRevision + 1uL, end)
                }
                assertEquals(2, phone.messageWindow(own, null).messages.size)
                phone.clearLocalHistory(own, page.historyRevision, end)
                assertTrue(phone.messageWindow(own, null).messages.isEmpty())
                assertThrows(MobileException.Unavailable::class.java) { phone.revealMessage(own, photo.id, null) }
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun attachmentBytesSurviveAnOfflineUploadAndVerifiedExport() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "files-").toFile()
        try {
            MobileSession.open(root.absolutePath, UUID.randomUUID().toString(), "Files").use { phone ->
                val own = phone.identity().accountId
                val bytes = ByteArray(256 * 1024) { it.toByte() }
                phone.beginFile(own, "sample.bin", false).use { upload ->
                    upload.writeChunk(bytes)
                    upload.writeChunk(byteArrayOf(9, 11))
                    phone.submitFile(upload)
                }
                val card = phone.history(own, 1u).single()
                assertEquals("sample.bin", card.attachment?.name)
                assertTrue(phone.attachmentStatus(own, card.id).ready)
                phone.exportFile(own, card.id).use { download ->
                    assertArrayEquals(bytes, download.readChunk())
                    assertArrayEquals(byteArrayOf(9, 11), download.readChunk())
                    assertTrue(download.readChunk().isEmpty())
                }

                val art = "89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f8cfc0f01f00050001ff89993d1d0000000049454e44ae426082"
                    .chunked(2).map { it.toInt(16).toByte() }.toByteArray()
                val marker = stickerName(art, stickerMime(art), "早安")
                phone.beginFile(own, marker, true).use { upload ->
                    upload.writeChunk(art)
                    phone.submitFile(upload)
                }
                val sent = phone.history(own, 1u).single()
                assertEquals("早安", sent.attachment?.sticker?.label)
                assertEquals("早安.png", sent.attachment?.name)
                assertEquals(listOf(sent.id), phone.findMessages(own, "早安").ids)
                assertEquals(listOf(sent.id), phone.findMessages(own, "🖼️").ids)
                assertTrue(phone.findMessages(own, "mt-sticker").ids.isEmpty())
                val preview = phone.attachmentPreview(own, sent.id)
                assertArrayEquals(art, preview)
                assertEquals(1, AvatarImage.preview(preview).width)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun offlineReplacementRetiresTheSessionAndRejectsTheOldBiometricBinding() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "replace-").toFile()
        val current = UUID.randomUUID().toString()
        val next = UUID.randomUUID().toString()
        val alias = "traveller"
        try {
            val (old, target) = MobileSession.register(root.absolutePath, alias, current, "Traveller").use { phone ->
                val account = phone.identity().accountId
                phone.securityEditor(account).use { flow ->
                    val before = phone.verifyDeviceUnlock(flow, current)
                    val changed = phone.rekeyAccount(flow, account, current, next, null)
                    assertNotEquals(account, changed)
                    assertThrows(MobileException.Locked::class.java) { phone.identity() }
                    before to changed
                }
            }
            assertThrows(MobileException.Conflict::class.java) {
                MobileSession.signInOnDevice(root.absolutePath, alias, next, null, old).close()
            }
            MobileSession.signIn(root.absolutePath, alias, next, null).use { phone ->
                assertEquals(old.deviceId, phone.identity().deviceId)
                assertEquals(target, phone.identity().accountId)
                assertTrue(phone.deviceOverview().siblings.isEmpty())
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

    @Test fun offlinePagesResolveTheOriginalMessageWithoutReplacingTheDraft() {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "history-").toFile()
        val password = UUID.randomUUID().toString()
        try {
            val first = MobileSession.open(root.absolutePath, password, "Reader").use { phone ->
                val own = phone.identity().accountId
                assertTrue(phone.groups(null).items.isEmpty())
                assertTrue(phone.groupCandidates(null).people.isEmpty())
                assertThrows(MobileException.InvalidInput::class.java) {
                    phone.beginTemporaryGroup("Trip", listOf("0".repeat(32)), TemporaryRule(90u, 60u, null)).close()
                }
                assertThrows(MobileException.Network::class.java) {
                    phone.beginGroup("Trip", listOf("0".repeat(32))).close()
                }
                assertThrows(MobileException.InvalidInput::class.java) { phone.groupHistory(own, null) }
                assertNotEquals(phone.groupOperationId(), phone.groupOperationId())
                assertFalse(phone.identity().connected)
                assertThrows(MobileException.InvalidInput::class.java) { phone.textExpiry(own) }
                assertThrows(MobileException.InvalidInput::class.java) { phone.setTextExpiry(own, 60_000uL) }
                assertThrows(MobileException.InvalidInput::class.java) {
                    phone.stageText(own, "Not timed", null, "a2".repeat(32), System.currentTimeMillis().toULong() + 30_000uL)
                }
                assertNull(phone.pendingSend(own))
                val original = phone.send(own, "Original", null, "a1".repeat(32))
                repeat(42) { index ->
                    phone.send(own, "Note ${index / 2}", original, (index + 1).toString(16).padStart(64, '0'))
                }
                phone.stageSend(own, "Queued", original, "c2".repeat(32))
                phone.saveDraft(own, "Still writing", original)
                phone.lock()
                original
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                val own = phone.identity().accountId
                val recent = phone.messageWindow(own, null)
                assertEquals(40, recent.messages.size)
                assertTrue(recent.older)
                assertFalse(recent.newer)
                assertEquals(first, recent.messages.last().replyTo)
                val matches = phone.findMessages(own, " ORiginal ")
                assertEquals(listOf(first), matches.ids)
                assertEquals(2000, matches.coverage.toInt())
                assertFalse(matches.truncated)
                assertTrue(phone.findMessages(own, "absent").ids.isEmpty())
                val quote = phone.messageWindow(own, matches.ids.single())
                assertEquals("Original", quote.messages.first().text)
                phone.favoriteText(own, first)
                val favorite = phone.favorites("original", 0u).items.single()
                assertEquals(first, favorite.messages.single().messageId)
                phone.editFavorite(favorite.version, "List", "", mapOf(first to "Note"))
                val updated = phone.favorites("List", 0u).items.single()
                assertEquals("Note", updated.notes[first])
                phone.removeFavorite(updated.version)
                val other = quote.messages.last().id
                val sameText = quote.messages.last().text
                val twin = quote.messages.first { it.id != other && it.text == sameText }
                val copied = phone.copyMessages(own, first, listOf(other, first))
                assertEquals(listOf("Original", sameText), copied)
                val clip = privateClip("Mesh Talk", requireNotNull(clipboardText(copied)))
                assertEquals("Original\n$sameText", clip.getItemAt(0).text.toString())
                assertTrue(clip.description.extras!!.getBoolean(android.content.ClipDescription.EXTRA_IS_SENSITIVE))
                assertEquals("Still writing", phone.draft(own).text)
                phone.favoriteMessages(own, first, listOf(other, first))
                phone.favoriteMessages(own, first, listOf(first, other))
                val group = phone.favorites("", 0u).items.single()
                assertEquals(listOf(first, other), group.messages.map { it.messageId })
                phone.editFavorite(group.version, "", "", mapOf(other to "Pack"))
                val annotated = phone.favorites("", 0u).items.single()
                assertEquals(mapOf(other to "Pack"), annotated.notes)
                phone.eraseLocalText(own, other)
                assertThrows(MobileException.Unavailable::class.java) {
                    phone.copyMessages(own, first, listOf(first, other))
                }
                assertTrue(phone.messageWindow(own, other).missing)
                assertEquals(sameText, phone.messageWindow(own, twin.id).messages.single { it.id == twin.id }.text)
                assertEquals(other, phone.favorites("", 0u).items.single().messages.last().messageId)
                phone.removeFavorite(annotated.version)
                assertTrue(phone.favorites("", 0u).items.isEmpty())
                assertTrue(quote.newer)
                assertFalse(quote.older)
                assertTrue(phone.messageWindow("bb".repeat(16), first).missing)
                val chats = phone.inboxPage(false, null, own)
                assertEquals(own, chats.selected?.accountId)
                assertTrue(chats.people.single().hasDraft)
                assertTrue(chats.people.single().hasPendingSend)
                assertTrue(phone.inboxPage(true, null, null).people.isEmpty())
                val pending = requireNotNull(phone.pendingSend(own))
                assertEquals("Queued", pending.text)
                assertEquals(first, pending.replyTo)
                assertFalse(pending.needsReview)
                assertNull(pending.expiresAtMs)
                val accepted = phone.send(own, pending.text, pending.replyTo, pending.requestId)
                assertEquals(accepted, phone.send(own, pending.text, pending.replyTo, pending.requestId))
                assertNull(phone.pendingSend(own))
                val beforeAction = phone.messageWindow(own, accepted).historyRevision
                phone.reactText(own, accepted, "👍", false)
                assertTrue(phone.messageWindow(own, accepted).historyRevision > beforeAction)
                var page = phone.reactionCounts(own, listOf(accepted), null)
                assertTrue("👍" in page.choices)
                var steps = 0
                while (page.pending) {
                    assertTrue(++steps <= 24)
                    page = phone.reactionCounts(own, listOf(accepted), requireNotNull(page.next))
                }
                assertTrue(page.items.single().mine)
                phone.reactText(own, accepted, "👍", true)
                phone.recallText(own, accepted)
                val recalled = phone.messageWindow(own, accepted).messages.single { it.id == accepted }
                assertTrue(recalled.unavailable && recalled.recalled && recalled.text.isEmpty())
                assertTrue(phone.findMessages(own, "Queued").ids.isEmpty())
                val operation = phone.forwardOperationId("1a".repeat(32))
                val selected = ForwardSelection(operation, own, first, listOf(first), own, false)
                assertEquals(1, phone.forwardText(selected).accepted.toInt())
                assertEquals(1, phone.forwardText(selected).accepted.toInt())
                assertEquals(2, phone.findMessages(own, "Original").ids.size)
                assertThrows(MobileException.Unavailable::class.java) {
                    phone.forwardText(selected.copy(anchor = accepted, messageIds = listOf(accepted)))
                }
                val lines = phone.history(own, 10u).filterNot { it.unavailable }.takeLast(2)
                assertEquals(2, lines.size)
                val merged = selected.copy(operationId = phone.forwardOperationId("1b".repeat(32)),
                    anchor = null, messageIds = lines.map { it.id }.reversed(), merged = true)
                assertEquals(1, phone.forwardText(merged).accepted.toInt())
                val card = phone.history(own, 1u).single()
                assertEquals(2, card.forwardedCount.toInt())
                assertEquals(lines.map { it.text }, phone.forwardedRecord(own, card.id, 0u).lines.map { it.text })
                assertEquals("Still writing", phone.draft(own).text)
                assertFalse(phone.identity().connected)
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }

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
                    val bytes = stream.toByteArray()
                    val cover = AvatarImage.encode(bytes, maxUrl = 32 * 1024)
                    assertTrue(cover.length <= 32 * 1024)
                    assertThrows(IllegalStateException::class.java) { AvatarImage.encode(bytes, maxUrl = 20) }
                    AvatarImage.encode(bytes)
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
                val card = phone.contactProfile(edited.accountId)
                assertEquals(edited.displayName, card.displayName)
                assertEquals(edited.bio, card.bio)
                assertEquals(edited.avatar, card.avatar)
                assertThrows(MobileException.Unavailable::class.java) { phone.contactProfile("99".repeat(16)) }
                assertThrows(MobileException.Conflict::class.java) { phone.saveMyProfile(current) }
                phone.setAppearance(current.accountId, AppearanceField.THEME, "oled")
                phone.setAppearance(current.accountId, AppearanceField.LANGUAGE, "zh-Hans")
                assertNull(phone.maintainHistory())
                assertTrue(phone.setHistoryRetention(0u, 86_400u))
                assertTrue(checkNotNull(phone.maintainHistory()) in 1uL..3_600_000uL)
                phone.lock()
                edited
            }
            MobileSession.signIn(root.absolutePath, "alice", password, null).use { phone ->
                assertEquals(saved, phone.myProfile())
                assertEquals("oled", phone.appearance().theme)
                assertEquals("zh-Hans", phone.appearance().language)
                val retention = phone.historyStorage()
                assertEquals(86_400u, retention.seconds)
                assertFalse(retention.cleanupPending)
                assertTrue(checkNotNull(retention.profileBytes) > 0uL)
                assertThrows(MobileException.Conflict::class.java) { phone.setHistoryRetention(0u, 1u) }
                assertTrue(phone.setHistoryRetention(86_400u, 0u))
                assertNull(phone.maintainHistory())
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
                assertThrows(MobileException.Unavailable::class.java) { phone.personalPolicy() }
                assertFalse(phone.identity().connected)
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
                val page = Timeline(phone.messageWindow(peer, null))
                val review = requireNotNull(page.contactSelection(1, id.accountId, id.deviceId, peer)).review
                phone.changeContact(review, ContactChange.HIDE)
                assertTrue(phone.inboxPage(false, null, peer).selectedExcluded)
                assertEquals(1u, phone.inbox().total)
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
                val hidden = phone.managedContacts(false, 0u).rows.single()
                assertEquals(peer, hidden.accountId)
                phone.restoreContact(hidden)
                assertEquals("Original draft", phone.draft(peer).text)
                assertEquals(2u, phone.inbox().total)
                val page = Timeline(phone.messageWindow(peer, null))
                val review = requireNotNull(page.contactSelection(2, original.accountId, original.deviceId, peer)).review
                phone.changeContact(review, ContactChange.DELETE)
                assertTrue(phone.inboxPage(false, null, peer).selectedExcluded)
                phone.restoreContact(phone.managedContacts(true, 0u).rows.single())
                assertEquals(2u, phone.inbox().total)
                phone.lock()
            }
            MobileSession.signIn(path, "second", second, null).use { phone ->
                assertEquals(other, phone.identity())
                assertTrue(phone.managedContacts(false, 0u).rows.isEmpty())
                assertTrue(phone.managedContacts(true, 0u).rows.isEmpty())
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
                assertFalse(me.routed)
                assertEquals(noOfficeAccess(), me.offices)
                assertThrows(MobileException.Network::class.java) { phone.availableOffices() }
                assertThrows(MobileException.Network::class.java) { phone.setRoutedDiscovery(true) }
                assertThrows(MobileException.Network::class.java) { phone.findDevice("192.0.2.1") }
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
            val binding = MobileSession.signIn(root.absolutePath, alias, password, null).use { phone ->
                assertEquals(original, phone.identity())
                assertFalse(phone.identity().connected)
                val checked = phone.securityEditor(original.accountId).use { editor ->
                    phone.verifyDeviceUnlock(editor, password)
                }
                phone.lock()
                checked
            }
            assertThrows(MobileException.Conflict::class.java) {
                MobileSession.signInOnDevice(root.absolutePath, alias, password, null,
                    binding.copy(deviceId = "another-device")).close()
            }
            MobileSession.signInOnDevice(root.absolutePath, alias, password, null, binding).use { phone ->
                assertEquals(original, phone.identity())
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
                val contact = phone.inbox().people.single { it.accountId == account }
                assertTrue(contact.hasDraft)
                val baseLabel = requireNotNull(contact.label)
                phone.editContact(account, baseLabel, true, "  旅伴  ")
                assertThrows(MobileException.Conflict::class.java) {
                    phone.editContact(account, baseLabel, false, "stale")
                }
                phone.lock()
                me
            }
            assertThrows(MobileException.Profile::class.java) {
                MobileSession.open(root.absolutePath, "incorrect password", null).close()
            }
            MobileSession.open(root.absolutePath, password, null).use { phone ->
                assertEquals(original, phone.identity())
                assertEquals("offline draft", phone.draft(account).text)
                val current = phone.inbox().people.single { it.accountId == account }
                assertEquals("旅伴", current.name)
                assertNotEquals(current.originalName, current.name)
                val label = requireNotNull(current.label)
                assertTrue(label.pinned)
                phone.editContact(account, label, false, "")
                assertEquals(current.originalName, phone.inbox().people.single { it.accountId == account }.name)
                phone.saveDraft(account, "", null)
                assertTrue(phone.draft(account).text.isEmpty())
                phone.lock()
            }
        } finally {
            root.deleteRecursively()
        }
    }
}
