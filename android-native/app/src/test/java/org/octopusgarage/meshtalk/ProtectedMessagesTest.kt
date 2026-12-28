package org.octopusgarage.meshtalk

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.Protection

class ProtectedMessagesTest {
    @Test fun leavingRevokesAnInFlightRevealEvenWhenTheSameMessageReopens() = runBlocking {
        val started = CompletableDeferred<Unit>()
        val done = CompletableDeferred<Unit>()
        var calls = 0
        val viewer = ProtectedMessages { source, id, password ->
            assertEquals("first", source)
            assertEquals("one", id)
            assertEquals("proof", password)
            calls++
            started.complete(Unit)
            done.await()
            TemporaryContent("body", null, null)
        }
        viewer.begin("first", "one", Protection.AUTHENTICATE)
        assertNull(viewer.current)
        viewer.foreground(true)
        viewer.begin("first", "one", Protection.AUTHENTICATE)
        val original = checkNotNull(viewer.current)
        assertNull(viewer.read(original, null))
        val late = async { viewer.read(original, "proof") }
        started.await()
        viewer.foreground(false)
        viewer.foreground(true)
        viewer.begin("first", "one", Protection.AUTHENTICATE)
        val next = checkNotNull(viewer.current)
        done.complete(Unit)
        assertNull(late.await())
        viewer.close(original)
        assertSame(next, viewer.current)
        assertEquals("body", viewer.read(next, "proof")?.text)
        assertEquals(2, calls)
        viewer.close(next)
        assertNull(viewer.read(next, "proof"))
    }

    @Test fun contentLifetimeNeverOutrunsEitherDeadline() {
        assertEquals(30_000L, TemporaryContent("body", null, null).lifetime(5000L))
        assertEquals(30_000L, TemporaryContent("body", null, 60_000L).lifetime(5000L))
        assertEquals(100L, TemporaryContent("body", null, 5100L).lifetime(5000L))
        assertEquals(0L, TemporaryContent("body", null, 4999L).lifetime(5000L))
    }
}
