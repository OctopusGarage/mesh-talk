package org.octopusgarage.meshtalk

import android.content.Intent
import android.os.Build
import android.os.SystemClock
import androidx.activity.compose.setContent
import androidx.compose.material3.MaterialTheme
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.mesh_talk_mobile.CallLine
import uniffi.mesh_talk_mobile.CallResult
import uniffi.mesh_talk_mobile.Message

// A real dialog has its own layout and accessibility window. Check the
// first visible choices on a full page without relying on a prior scroll.
class CallHistoryDeviceTest {
    @Test fun directCallLabelAndPickerNeighborAreVisibleOnALongPage() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val context = instrumentation.targetContext
        val activity = instrumentation.startActivitySync(
            Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
        ) as MainActivity
        try {
            val automation = instrumentation.uiAutomation
            fun visible(vararg labels: String): Boolean {
                val deadline = SystemClock.elapsedRealtime() + 15_000
                do {
                    if (Build.VERSION.SDK_INT >= 34) automation.clearCache()
                    val root = automation.rootInActiveWindow
                    if (root != null && root.packageName?.toString() == context.packageName) {
                        // Compose exposes virtual children. Inspect one fresh
                        // tree so both labels must be visible together.
                        val remaining = labels.toMutableSet()
                        val nodes = mutableListOf(root)
                        var index = 0
                        while (index < nodes.size && index < 256) {
                            val node = nodes[index++]
                            if (node.isVisibleToUser) {
                                val text = node.text?.toString().orEmpty()
                                remaining.removeAll { it in text }
                            }
                            if (remaining.isEmpty()) return true
                            repeat(node.childCount) { i -> node.getChild(i)?.let(nodes::add) }
                        }
                    }
                    SystemClock.sleep(150)
                } while (SystemClock.elapsedRealtime() < deadline)
                return false
            }
            val call = CallLine("sample", 1uL, false, true, CallResult.COMPLETED, 65uL)
            instrumentation.runOnMainSync {
                activity.setContent { MaterialTheme { CallLineItem(call) } }
            }
            val title = activity.getString(R.string.call_received, activity.getString(R.string.call_video))
            assertTrue("Call direction, medium and duration", visible(title, "1:05"))
            val rows = List(40) { index ->
                Message(null, "id$index", "Row $index", false, index.toULong(), false, null,
                    index == 38, false, false, null, 0u, null, false, null, null)
            }
            instrumentation.runOnMainSync {
                activity.setContent { MaterialTheme { MessagePicker("id39", rows, close = {}, save = {}) } }
            }
            assertTrue("Selected and previous eligible message", visible("Row 39", "Row 37"))
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }
}
