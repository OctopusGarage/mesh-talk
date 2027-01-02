package org.octopusgarage.meshtalk

import android.app.Notification
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test

class MessageNotificationTest {
    @Test fun liveServiceIsPrivateAndCanOnlyAdvertiseMessaging() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val component = android.content.ComponentName(context, LiveMessagingService::class.java)
        val service = context.packageManager.getServiceInfo(component, 0)
        assertFalse(service.exported)
        if (android.os.Build.VERSION.SDK_INT >= 34) {
            assertEquals(android.content.pm.ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING,
                service.foregroundServiceType)
        }
        val running = liveNotification(context, java.util.UUID.randomUUID().toString())
        assertTrue(running.flags and Notification.FLAG_ONGOING_EVENT != 0)
        assertEquals(1, running.actions.size)
        assertEquals(context.getString(R.string.live_stop_lock), running.actions.single().title)
        val call = incomingNotification(context)
        assertEquals(Notification.CATEGORY_CALL, call.category)
        assertEquals(30_000L, call.timeoutAfter)
        assertTrue(call.actions.isNullOrEmpty())
        for (notice in listOf(call, running)) {
            assertEquals(Notification.VISIBILITY_SECRET, notice.visibility)
            assertTrue(notice.flags and Notification.FLAG_LOCAL_ONLY != 0)
            assertNull(notice.fullScreenIntent)
            assertNull(notice.publicVersion)
            assertEquals(context.getString(R.string.app_name), notice.extras.getCharSequence(Notification.EXTRA_TITLE))
            assertEquals(context.packageName, notice.contentIntent.creatorPackage)
        }
    }

    @Test fun alertsCarryOnlyGenericTextAndExpireOnTheirOwn() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val notice = messageNotification(context)
        assertEquals(Notification.VISIBILITY_SECRET, notice.visibility)
        assertTrue(notice.flags and Notification.FLAG_LOCAL_ONLY != 0)
        assertTrue(notice.flags and Notification.FLAG_AUTO_CANCEL != 0)
        assertTrue(notice.flags and Notification.FLAG_ONLY_ALERT_ONCE != 0)
        assertEquals(60_000L, notice.timeoutAfter)
        assertEquals(context.getString(R.string.app_name), notice.extras.getCharSequence(Notification.EXTRA_TITLE))
        assertEquals(context.getString(R.string.message_alert_body), notice.extras.getCharSequence(Notification.EXTRA_TEXT))
        assertNull(notice.publicVersion)
        assertNull(notice.fullScreenIntent)
        assertTrue(notice.actions.isNullOrEmpty())
        assertEquals(context.packageName, notice.contentIntent.creatorPackage)
    }
}
