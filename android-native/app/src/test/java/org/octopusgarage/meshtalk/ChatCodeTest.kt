package org.octopusgarage.meshtalk

import org.junit.Assert.*
import org.junit.Test

class ChatCodeTest {
    @Test fun matchesDesktopFencesWithoutRenderingMixedProse() {
        val ticks = "```"
        for (body in listOf("  if (x) {\n\tgo()\n}\n\n", "\r\n  x\r\n", "${ticks}js\n$ticks\n$ticks`", "",
            "<script>@alice https://example.org</script>")) {
            val code = ChatCode(body, "c++")
            assertEquals(code, chatCode(code.fenced()))
        }
        assertEquals("${ticks}rust\nfn main() {}\n$ticks", ChatCode("fn main() {}", "rust").fenced())
        for (text in listOf("ordinary", "before\n$ticks\nx\n$ticks", "$ticks\nx", "$ticks\nx\n$ticks\nafter",
            "${ticks}html onclick=x\nx\n$ticks", "$ticks\nx\n$ticks\ny\n$ticks", "$ticks`\nx\n$ticks",
            "$ticks${"t".repeat(33)}\nx\n$ticks")) {
            assertNull(chatCode(text))
        }
    }

    @Test fun clipboardKeepsIndentationAndRemovesOnlyWholeMessageFences() {
        val code = "  print(1)\n"
        val fenced = ChatCode(code, "python").fenced()
        assertEquals(code, clipboardText(listOf(fenced)))
        assertEquals("first\n$code\nlast", clipboardText(listOf("first", fenced, "last")))
        assertEquals("before $fenced", clipboardText(listOf("before $fenced")))
        assertNull(clipboardText(emptyList()))
        assertNull(clipboardText(listOf(ChatCode("", "").fenced())))
    }

    @Test fun wrappingAndUnwrappingAComposerPreservesReplyAndClearsSendIdentity() {
        val draft = Composer("  hello", "parent", "retry")
        val wrapped = requireNotNull(draft.toggleCode())
        assertEquals(Composer("```\n  hello\n```", "parent"), wrapped)
        assertEquals(Composer("  hello", "parent"), wrapped.toggleCode())
        assertNull(Composer("字".repeat(2730)).toggleCode())
        assertNull(Composer("`".repeat(3000)).toggleCode())
        assertNull(Composer("   ").toggleCode())
    }
}
