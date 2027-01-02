package org.octopusgarage.meshtalk

import android.os.SystemClock
import uniffi.mesh_talk_mobile.Message

internal fun Message.translatable() = copyable() && text.isNotBlank() && text.length <= 8000 &&
    text.codePointCount(0, text.length) <= 4000

internal fun Composer.translatable() = valid && requestId == null && expiresAtMs == null &&
    protection == null && text.codePointCount(0, text.length) <= 4000

// Resolve on the existing session dispatcher. No message history, account
// identifiers, authors or quoted text are included in a service request.
internal class ChatTranslations(
    private val access: MessageAccess, private val page: (String) -> Timeline?,
    private val editor: (String) -> Composer?, private val generation: () -> Long,
) {
    fun message(chat: String, row: Message): TranslationSource? {
        val visible = page(chat) ?: return null
        if (visible.busy || !row.translatable()) return null
        val anchor = visible.anchor
        val ticket = generation()
        return TranslationSource(row.text, current = {
            val now = page(chat)
            ticket == generation() && now != null && !now.busy && now.anchor == anchor &&
                now.visible(SystemClock.elapsedRealtime()).any {
                    it.id == row.id && it.translatable() && it.text == row.text
                }
        }, read = {
            access(false) { it.copyMessages(chat, anchor, listOf(row.id)).singleOrNull() }
        })
    }

    fun draft(chat: String, draft: Composer, edit: (Composer) -> Unit): TranslationSource? {
        if (!draft.translatable() || draft != editor(chat)) return null
        val ticket = generation()
        return TranslationSource(draft.text, current = {
            ticket == generation() && editor(chat) == draft && page(chat)?.busy == false
        }, read = {
            access(false) { owner ->
                draft.text.takeIf { owner.identity().accountId == chat || owner.textExpiry(chat) == null }
            }
        }, replace = { text ->
            if (ticket == generation() && editor(chat) == draft) {
                val translated = draft.edit(text)
                if (translated.valid) edit(translated)
            }
        })
    }
}
