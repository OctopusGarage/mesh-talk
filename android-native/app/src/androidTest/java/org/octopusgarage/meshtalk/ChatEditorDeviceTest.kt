package org.octopusgarage.meshtalk

import android.app.UiAutomation
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.view.accessibility.AccessibilityNodeInfo
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import uniffi.mesh_talk_mobile.GroupMember
import uniffi.mesh_talk_mobile.Message
import uniffi.mesh_talk_mobile.Protection

// Use only a dedicated emulator. The UI automation session drives the
// foreground editor and viewer with synthetic data. No network required.
class ChatEditorDeviceTest {
    @Test fun typingAndChoosingANamePreservesTheDraftWithoutRepeatedLookups() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("editorFixture") == "isolated")
        assumeTrue(Build.VERSION.SDK_INT >= 33)
        val runner = InstrumentationRegistry.getInstrumentation()
        val activity = runner.startActivitySync(
            Intent(runner.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val initial = Composer("Saved @A", "original")
        val latest = AtomicReference(initial)
        val loads = AtomicInteger()
        val sends = AtomicInteger()
        try {
            runner.runOnMainSync {
                activity.setContent {
                    MaterialTheme {
                        var draft by remember { mutableStateOf(initial) }
                        Column(Modifier.safeDrawingPadding()) {
                            ChatEditor(draft, emptyMap(), true, false, false, false, true,
                                jump = {}, edit = { draft = it; latest.set(it) }, send = { sends.incrementAndGet() },
                                attach = null, members = {
                                    loads.incrementAndGet()
                                    listOf(GroupMember("one", "An Na", false, false),
                                        GroupMember("two", "Alice", true, false))
                                })
                        }
                    }
                }
            }
            val ui = runner.uiAutomation
            node(ui) { it.isEditable && it.text?.toString() == initial.text }
            runner.waitForIdleSync()
            assertEquals(0, loads.get())
            type(ui, "Hi @")
            node(ui) { it.text?.toString() == "@Alice" }
            type(ui, "Hi @an")
            node(ui) { it.isEditable && it.text?.toString() == "Hi @an" }
            val choice = node(ui) { it.text?.toString() == "@An Na" }
            val button = generateSequence(choice) { it.parent }.first { it.isClickable }
            assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            node(ui) { it.isEditable && it.text?.toString() == "Hi @An Na " }
            assertEquals(Composer("Hi @An Na ", "original"), latest.get())
            assertEquals(1, loads.get())
            assertEquals(0, sends.get())
        } finally {
            runner.runOnMainSync { activity.finish() }
        }
    }

    @Test fun timerReadFailureBlocksSendingAndRetryPreservesTheDraft() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("editorFixture") == "isolated")
        assumeTrue(Build.VERSION.SDK_INT >= 33)
        val runner = InstrumentationRegistry.getInstrumentation()
        val activity = runner.startActivitySync(
            Intent(runner.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val loads = AtomicInteger()
        val saves = AtomicInteger()
        val sent = AtomicReference<ULong?>(null)
        val attempts = AtomicInteger()
        val draft = Composer("Keep my text")
        val chosen = AtomicReference<Protection?>(null)
        val target = TimerTarget("first", TextTimers { id, replacement ->
            assertEquals("first", id)
            when {
                replacement != null -> replacement.also { saves.incrementAndGet() }
                loads.incrementAndGet() == 1 -> null
                else -> TextLifetime.Keep
            }
        })
        try {
            runner.runOnMainSync {
                activity.setContent {
                    MaterialTheme {
                        Column(Modifier.safeDrawingPadding()) {
                            var current by remember { mutableStateOf(draft) }
                            ChatEditor(current, emptyMap(), true, false, false, false, true,
                                jump = {}, edit = { current = it },
                                send = { attempts.incrementAndGet(); sent.set(it); chosen.set(current.protection) },
                                attach = {}, timer = target)
                        }
                    }
                }
            }
            val ui = runner.uiAutomation
            fun findText(value: String) = node(ui) { it.text?.toString() == value }
            fun click(item: AccessibilityNodeInfo) {
                val button = generateSequence(item) { it.parent }.first { it.isClickable }
                assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            }
            fun sendButton(): AccessibilityNodeInfo {
                val icon = node(ui) { it.contentDescription?.toString() == activity.getString(R.string.send_message) }
                return generateSequence(icon) { it.parent }.first { it.isClickable || !it.isEnabled }
            }
            val retry = findText(activity.getString(R.string.timer_retry))
            val disabled = sendButton()
            assertFalse(disabled.isEnabled)
            disabled.performAction(AccessibilityNodeInfo.ACTION_CLICK)
            runner.waitForIdleSync()
            assertEquals(0, attempts.get())
            click(retry)
            fun label(id: Int) = activity.getString(R.string.timer_status, activity.getString(id))
            click(findText(label(R.string.timer_keep)))
            click(findText(activity.getString(R.string.timer_five_minutes)))
            findText(label(R.string.timer_five_minutes))
            click(findText(activity.getString(R.string.protection_title)))
            click(findText(activity.getString(R.string.reveal_verify)))
            findText(label(R.string.timer_five_minutes))
            val attach = node(ui) { it.contentDescription?.toString() == activity.getString(R.string.protected_photo) }
            assertTrue(generateSequence(attach) { it.parent }.first { it.isClickable }.isEnabled)
            node(ui) { it.isEditable && it.text?.toString() == draft.text }
            assertNull(sent.get())
            assertEquals(2, loads.get())
            assertEquals(1, saves.get())
            assertTrue(sendButton().isEnabled)
            click(sendButton())
            runner.waitForIdleSync()
            assertEquals(1, attempts.get())
            assertEquals(300_000uL, sent.get())
            assertEquals(Protection.AUTHENTICATE, chosen.get())
        } finally {
            runner.runOnMainSync { activity.finish() }
        }
    }

    @Test fun protectedViewerRequiresNewProofAfterHidingAndBackgrounding() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("editorFixture") == "isolated")
        assumeTrue(Build.VERSION.SDK_INT >= 33)
        val runner = InstrumentationRegistry.getInstrumentation()
        val activity = runner.startActivitySync(
            Intent(runner.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val attempts = AtomicInteger()
        val row = Message(null, "one", "", false, 0uL, false, null, true, false, false, null, 0u, null,
            false, Protection.AUTHENTICATE, null)
        val reader = ProtectedMessages { _, _, password ->
            attempts.incrementAndGet()
            if (password == "local") TemporaryContent("Revealed only here", null, null) else null
        }
        try {
            runner.runOnMainSync {
                reader.foreground(true)
                activity.setContent {
                    MaterialTheme {
                        Text("Ordinary history", Modifier.safeDrawingPadding())
                        ProtectedViewer(reader, "chat", mapOf(row.id to row))
                    }
                }
            }
            val ui = runner.uiAutomation
            fun open() {
                runner.runOnMainSync { reader.begin("chat", row.id, Protection.AUTHENTICATE) }
                node(ui) { it.isEditable && it.isPassword }
            }
            fun click(id: Int) {
                val label = node(ui) { it.text?.toString() == activity.getString(id) }
                val button = generateSequence(label) { it.parent }.first { it.isClickable && it.isEnabled }
                assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            }
            fun verify() {
                type(ui, "local")
                node(ui) { it.isEditable && !it.text.isNullOrEmpty() }
                click(R.string.reveal_verify)
                node(ui) { it.text?.toString() == "Revealed only here" }
            }
            open()
            assertEquals(0, attempts.get())
            verify()
            click(R.string.reveal_hide)
            node(ui) { it.text?.toString() == "Ordinary history" }
            open()
            assertEquals(1, attempts.get())
            verify()
            runner.runOnMainSync {
                reader.foreground(false)
                reader.foreground(true)
            }
            node(ui) { it.text?.toString() == "Ordinary history" }
            open()
            assertEquals(2, attempts.get())
            runner.runOnMainSync { reader.close(checkNotNull(reader.current)) }
        } finally {
            runner.runOnMainSync { activity.finish() }
        }
    }

    @Test fun translatingOnlySendsAfterConfirmationAndNeverReplacesADraftByItself() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("editorFixture") == "isolated")
        assumeTrue(Build.VERSION.SDK_INT >= 33)
        val runner = InstrumentationRegistry.getInstrumentation()
        val activity = runner.startActivitySync(
            Intent(runner.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val count = AtomicInteger()
        val submitted = AtomicReference("Hello")
        val original = TranslationSource("Hello", { true }, { submitted.get() }, submitted::set)
        val service = object : TranslationService {
            override suspend fun languages(method: TranslationMethod) =
                if (method == TranslationMethod.Google) listOf(LanguagePair("auto", "es")) else emptyList()

            override suspend fun translate(
                input: TranslationSource, method: TranslationMethod, pair: LanguagePair,
            ): String {
                assertSame(original, input)
                assertEquals(TranslationMethod.Google, method)
                assertEquals("es", pair.target)
                count.incrementAndGet()
                return "Hola"
            }
        }
        try {
            runner.runOnMainSync {
                activity.setContent {
                    MaterialTheme {
                        var opened by remember { mutableStateOf(true) }
                        if (opened) TranslationDialog(original, { opened = false }, service)
                        else Text("Reviewed", Modifier.safeDrawingPadding())
                    }
                }
            }
            val ui = runner.uiAutomation
            fun find(label: Int) = node(ui) { it.text?.toString() == activity.getString(label) }
            fun click(label: Int) {
                val button = generateSequence(find(label)) { it.parent }.first { it.isClickable && it.isEnabled }
                assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            }
            find(R.string.translate_unavailable)
            assertEquals(0, count.get())
            click(R.string.translate_google)
            find(R.string.translate_disclosure)
            assertEquals(0, count.get())
            click(R.string.translate_confirm)
            node(ui) { it.text?.toString() == "Hola" }
            assertEquals(1, count.get())
            assertEquals("Hello", submitted.get())
            click(R.string.translate_replace)
            node(ui) { it.text?.toString() == "Reviewed" }
            assertEquals("Hola", submitted.get())
            assertEquals(1, count.get())
        } finally {
            runner.runOnMainSync { activity.finish() }
        }
    }

    @Test fun aTranscriptDoesNotReplaceTheRecordedNoteUntilReviewed() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("editorFixture") == "isolated")
        assumeTrue(Build.VERSION.SDK_INT >= 33)
        val runner = InstrumentationRegistry.getInstrumentation()
        val activity = runner.startActivitySync(
            Intent(runner.targetContext, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        val clip = VoiceClip.recorded("0000ftypfake".toByteArray(), 3000)
        val transcript = TakeTranscript(TakeTranscriber { submitted, language ->
            assertSame(clip, submitted)
            assertEquals("auto", language)
            "Recorded words"
        })
        val writes = AtomicInteger()
        try {
            runner.runOnMainSync {
                activity.setContent {
                    MaterialTheme {
                        var note by remember { mutableStateOf("Typed note") }
                        Column(Modifier.safeDrawingPadding()) {
                            Text("Note = $note")
                            TranscriptionReview(transcript, clip, note, { true }) {
                                writes.incrementAndGet()
                                note = it
                            }
                        }
                    }
                }
            }
            val ui = runner.uiAutomation
            fun click(label: Int) {
                val item = node(ui) { it.text?.toString() == activity.getString(label) }
                val button = generateSequence(item) { it.parent }.first { it.isClickable && it.isEnabled }
                assertTrue(button.performAction(AccessibilityNodeInfo.ACTION_CLICK))
            }
            click(R.string.speech_transcribe)
            node(ui) { it.text?.toString() == "Recorded words" }
            node(ui) { it.text?.toString() == "Note = Typed note" }
            assertEquals(0, writes.get())
            click(R.string.speech_replace)
            node(ui) { it.text?.toString() == "Note = Recorded words" }
            assertNull(transcript.text)
            assertEquals(1, writes.get())
        } finally {
            runner.runOnMainSync { activity.finish() }
        }
    }

    private fun type(ui: UiAutomation, value: String) {
        val input = node(ui) { it.isEditable }
        val args = Bundle().apply {
            putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, value)
        }
        assertTrue(input.performAction(AccessibilityNodeInfo.ACTION_SET_TEXT, args))
    }

    private fun node(ui: UiAutomation, select: (AccessibilityNodeInfo) -> Boolean): AccessibilityNodeInfo {
        val until = SystemClock.elapsedRealtime() + 30_000
        while (SystemClock.elapsedRealtime() < until) {
            if (Build.VERSION.SDK_INT >= 33) ui.clearCache()
            val root = ui.rootInActiveWindow
            if (root?.packageName?.toString() == InstrumentationRegistry.getInstrumentation().targetContext.packageName) {
                val queue = ArrayDeque<AccessibilityNodeInfo>()
                queue.add(root)
                while (queue.isNotEmpty()) {
                    val current = queue.removeFirst()
                    if (current.isVisibleToUser && select(current)) return current
                    repeat(current.childCount) { current.getChild(it)?.let(queue::addLast) }
                }
            }
            SystemClock.sleep(100)
        }
        throw AssertionError("Expected editor control is missing")
    }
}
