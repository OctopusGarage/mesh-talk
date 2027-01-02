package org.octopusgarage.meshtalk

import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.net.HttpURLConnection
import java.net.URI
import org.junit.Assert.*
import org.junit.Test
import kotlinx.coroutines.runBlocking

class TranslationTransferTest {
    private class Endpoint(val code: Int = 200, val body: ByteArray = byteArrayOf(65),
        val known: Boolean = false) : HttpURLConnection(URI("https://example.invalid").toURL()) {
        val posted = ByteArrayOutputStream()
        var released = false
        var reads = 0
        override fun usingProxy() = false
        override fun connect() { connected = true }
        override fun disconnect() { released = true }
        override fun getOutputStream() = posted
        override fun getInputStream(): ByteArrayInputStream {
            reads++
            return ByteArrayInputStream(body)
        }
        override fun getResponseCode() = code
        override fun getContentLengthLong() = if (known) body.size.toLong() else -1L
        fun noRedirect() = !instanceFollowRedirects && fixedContentLength == posted.size()
    }

    @Test fun onePostSkipsCachesRedirectsAndImplicitReplay() = runBlocking {
        val site = Endpoint()
        val bytes = "q=a%2Bb%26&tl=zh-TW".toByteArray()
        val result = translationPost(site, bytes, "application/x-www-form-urlencoded") { true }
        assertArrayEquals(bytes, site.posted.toByteArray())
        assertEquals("POST", site.requestMethod)
        assertEquals("MeshTalk", site.getRequestProperty("User-Agent"))
        assertFalse(site.useCaches)
        assertTrue(site.noRedirect())
        assertNull(site.getRequestProperty("Authorization"))
        assertTrue(site.released)
        assertArrayEquals(site.body, result)
    }

    @Test fun staleSourceBeforeCommitSendsNothingAndAChangedChatDiscardsTheReply() = runBlocking {
        val site = Endpoint()
        assertNull(translationPost(site, byteArrayOf(65), "text/plain") { false })
        assertEquals(0, site.posted.size())
        assertTrue(site.released)
        val changedDuringSetup = Endpoint()
        assertNull(translationPost(changedDuringSetup, byteArrayOf(65), "text/plain",
            authorize = { false }) { true })
        assertEquals(0, changedDuringSetup.posted.size())
        assertTrue(changedDuringSetup.released)
        val inflight = Endpoint()
        assertNull(translationPost(inflight, byteArrayOf(65), "text/plain") { inflight.posted.size() == 0 })
        assertEquals(1, inflight.posted.size())
        assertTrue(inflight.released)
    }

    @Test fun declaredAndChunkedReplyBudgetsMatchAndRedirectsDoNotReadBodies() = runBlocking {
        for (known in listOf(true, false)) {
            val over = Endpoint(body = ByteArray(262145), known = known)
            assertNull(translationPost(over, byteArrayOf(65), "text/plain") { true })
            assertEquals(if (known) 0 else 1, over.reads)
            assertTrue(over.released)
            val exact = Endpoint(body = ByteArray(262144), known = known)
            assertEquals(262144, translationPost(exact, byteArrayOf(65), "text/plain") { true }?.size)
        }
        for (code in listOf(301, 302, 307, 401, 429, 500)) {
            val rejected = Endpoint(code)
            assertNull(translationPost(rejected, byteArrayOf(65), "text/plain") { true })
            assertEquals(0, rejected.reads)
            assertTrue(rejected.released)
        }
    }
}
