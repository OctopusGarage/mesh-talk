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
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import uniffi.mesh_talk_mobile.GroupMember

// Use only a dedicated emulator. The UI automation session drives the
// foreground editor with a synthetic, bounded roster. No network required.
class GroupMentionsDeviceTest {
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
