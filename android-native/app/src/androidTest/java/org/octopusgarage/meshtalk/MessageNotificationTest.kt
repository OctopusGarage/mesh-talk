package org.octopusgarage.meshtalk

import android.app.Notification
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test

class MessageNotificationTest {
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
