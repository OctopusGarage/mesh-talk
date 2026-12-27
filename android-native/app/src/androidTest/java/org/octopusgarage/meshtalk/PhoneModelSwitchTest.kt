package org.octopusgarage.meshtalk

import android.app.Application
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.nio.file.Files
import java.util.UUID
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.AppearanceField

class PhoneModelSwitchTest {
    @Test fun switchDuringDraftDebounceClearsOldUiAndReopensTheRightDraft() = runBlocking {
        val base = InstrumentationRegistry.getInstrumentation().targetContext.noBackupFilesDir
        val root = Files.createTempDirectory(base.toPath(), "switch-ui-").toFile()
        val app = object : Application() {
            override fun getNoBackupFilesDir(): File = root
        }
        val store = ViewModelStore()
        val phone = withContext(Dispatchers.Main) {
            ViewModelProvider(store, ViewModelProvider.AndroidViewModelFactory(app))[PhoneModel::class.java]
        }
        val password = UUID.randomUUID().toString()
        suspend fun await(predicate: (PhoneState) -> Boolean): PhoneState {
            val state = withTimeout(180_000) {
                phone.state.first { it.entryUnavailable || it.problem != null || predicate(it) }
            }
            assertFalse(state.entryUnavailable)
            assertNull(state.problem)
            return state
        }
        suspend fun openNotes() {
            val home = await { state ->
                val account = state.me?.accountId
                account != null && state.people.any { it.accountId == account }
            }
            val me = checkNotNull(home.me)
            withContext(Dispatchers.Main) {
                phone.open(home.people.single { it.accountId == me.accountId })
            }
            await { it.peer != null && !it.loading }
        }
        suspend fun switch() {
            withContext(Dispatchers.Main) {
                phone.lock()
                val locked = phone.state.value
                assertNull(locked.me)
                assertNull(locked.peer)
                assertNull(locked.appearance)
                assertNull(phone.profile.view)
                assertTrue(locked.people.isEmpty() && locked.messages.isEmpty())
                assertEquals(Composer(), locked.composer)
                assertNull(phone.linking.devicesView)
                assertEquals(NetworkState.Off, locked.network)
            }
            await { it.entry?.form == AccountForm.SignIn }
        }
        try {
            await { it.entry?.form == AccountForm.Create }
            withContext(Dispatchers.Main) { phone.unlock("One", "alice", password, null) }
            openNotes()
            val first = phone.state.value.me
            withContext(Dispatchers.Main) { phone.chooseAppearance(AppearanceField.LANGUAGE, "es") }
            await { it.appearance?.language == "es" && !it.changingAppearance }
            withContext(Dispatchers.Main) {
                phone.edit(Composer("Only Alice"))
                phone.linking.showDevices()
            }
            switch()
            withContext(Dispatchers.Main) {
                phone.selectForm(AccountForm.Create)
                phone.unlock("Two", "bob", password, null)
            }
            openNotes()
            assertNotEquals(first, phone.state.value.me)
            assertNull(await { it.appearance != null }.appearance?.language)
            assertEquals(Composer(), phone.state.value.composer)
            switch()
            withContext(Dispatchers.Main) { phone.unlock(null, "alice", password, null) }
            openNotes()
            assertEquals(first, phone.state.value.me)
            assertEquals("es", await { it.appearance != null }.appearance?.language)
            assertEquals("Only Alice", phone.state.value.composer.text)
            switch()
        } finally {
            withContext(Dispatchers.Main) { store.clear() }
            root.deleteRecursively()
        }
    }
}
