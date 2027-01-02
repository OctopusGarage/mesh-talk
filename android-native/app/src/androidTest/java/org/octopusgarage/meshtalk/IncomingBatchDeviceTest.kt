package org.octopusgarage.meshtalk

import android.content.ClipData
import android.content.Intent
import android.net.Uri
import org.junit.Assert.*
import org.junit.Test

class IncomingBatchDeviceTest {
    @Test fun multipleStreamsRequireOneBoundedOrderedListWithNoConflictingGrants() {
        fun file(index: Int) = Uri.parse("content://files.invalid/entry/$index")
        fun share(items: List<Uri>) = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "*/*"
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(items))
            putExtra(Intent.EXTRA_TEXT, "Do not forward")
        }
        val items = List(MAX_DOCUMENTS) { file(it) }
        val request = share(items)
        assertNotNull(readShare(request))
        assertNull(readShare(share(emptyList())))
        assertNull(readShare(share(items + file(MAX_DOCUMENTS))))
        assertNull(readShare(share(listOf(file(0), file(0)))))
        assertNull(readShare(share(listOf(file(0), Uri.parse("file:///tmp/secret")))))
        assertNull(readShare(share(items).setFlags(0)))
        assertNull(readShare(share(items).addFlags(Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY)))
        assertNull(readShare(share(items).setAction(Intent.ACTION_SEND)))
        assertNull(readShare(share(items).putExtra(Intent.EXTRA_STREAM, "wrong")))
        val clip = ClipData.newRawUri("files", file(0))
        request.clipData = clip
        assertNull(readShare(request))
        items.drop(1).forEach { clip.addItem(ClipData.Item(it)) }
        request.type = "image/*"
        val batch = readShare(request) as ShareInput.Document
        assertEquals(items, batch.sources)
        assertFalse(batch.photo)
        assertNull(readShare(share(items.reversed()).apply { clipData = clip }))
    }
}
