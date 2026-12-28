package org.octopusgarage.meshtalk

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.*
import org.junit.Test
import uniffi.mesh_talk_mobile.GroupMember

class GroupMentionsTest {
    private fun input(text: String, at: Int = text.length) = TextFieldValue(text, TextRange(at))

    @Test fun usesTheCaretAndKeepsTheSuffixReplyAndImeCompositionIntact() {
        val typed = input("🚲 @山  later", "🚲 @山 ".length)
        assertEquals("山 ", typed.mentionQuery())
        val next = requireNotNull(typed.mention("山 风"))
        assertEquals("🚲 @山 风  later", next.text)
        assertEquals(TextRange("🚲 @山 风 ".length), next.selection)
        val draft = Composer(typed.text, "original", "stale-request")
        assertEquals(Composer(next.text, "original"), draft.edit(next.text))
        assertNull(typed.copy(composition = TextRange(4, 5)).mention("山 风"))
        assertNull(typed.copy(selection = TextRange(1, 4)).mentionQuery())
        assertNull(typed.mention("another"))
    }

    @Test fun rejectsAddressesUrlsCodeMultipleAtSignsAndPartialTokens() {
        for (text in listOf("mail@a", "山@a", "𐐀@a", "1@a", "_@a", "@@a", "@a\nb", "https://x/@a",
            "see HTTP://x/@a", "@foo@b", "hello")) {
            assertNull(text, input(text).mentionQuery())
        }
        val code = ChatCode("@someone", "text").fenced()
        assertNull(input(code, code.indexOf("someone")).mentionQuery())
        assertEquals("", input("@").mentionQuery())
        assertEquals("a", input("hello，@a! ", "hello，@a".length).mentionQuery())
        assertEquals("a", input("@one @a").mentionQuery())
    }

    @Test fun suggestionsAreDisplayNamesAndNeverFallbackAccountIds() {
        fun member(id: String, name: String?, self: Boolean = false) = GroupMember(id, name, false, self)
        val members = listOf(member("one", "Self", true), member("two", null), member("three", " "),
            member("four", "An Na"), member("five", "An Na"), member("six", "Max"), member("seven", "X\nY"))
        assertEquals(listOf("An Na", "Max"), mentionNames(members, ""))
        assertEquals(listOf("An Na"), mentionNames(members, "aN "))
        assertTrue(mentionNames(members, "Self").isEmpty())
        assertEquals("@An Na ", input("@aN").mention("An Na")?.text)
        assertNull(input("字".repeat(2730) + " @").mention("An Na"))
    }
}
