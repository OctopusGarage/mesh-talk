package org.octopusgarage.meshtalk

import android.os.SystemClock
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Call
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Info
import androidx.compose.material.icons.filled.Search
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.mesh_talk_mobile.Message
import uniffi.mesh_talk_mobile.GroupMember
import kotlinx.coroutines.launch
import kotlinx.coroutines.delay
import java.text.DateFormat
import java.util.Date

@Composable
internal fun Conversation(ui: PhoneState, phone: PhoneModel) {
    val peer = ui.peer ?: return
    val colors = LocalMeshColors.current
    var detail by remember(peer.accountId) { mutableStateOf(false) }
    var searching by remember(ui.lockGeneration, peer.accountId) { mutableStateOf(ui.openingMatch != null) }
    val actions = rememberCoroutineScope()
    var saving by remember(peer.accountId) { mutableStateOf(false) }
    var picking by remember(peer.accountId) { mutableStateOf<String?>(null) }
    var forwarding by remember(ui.lockGeneration, peer.accountId) { mutableStateOf<String?>(null) }
    var record by remember(ui.lockGeneration, peer.accountId) { mutableStateOf<String?>(null) }
    var erasing by remember(peer.accountId) { mutableStateOf<String?>(null) }
    var recalling by remember(peer.accountId) { mutableStateOf<String?>(null) }
    var notice by remember(peer.accountId) { mutableStateOf<Int?>(null) }
    val list = rememberLazyListState()
    val notes = peer.accountId == ui.me?.accountId
    val title = if (notes) stringResource(R.string.message_self) else peer.name
    val active = ui.network == NetworkState.Active
    val online = peer.nearby && active
    val page = ui.timeline
    var copying by remember(ui.lockGeneration, peer.accountId, page.anchor) { mutableStateOf<String?>(null) }
    val visible = visibleRows(page, phone::refreshTimeline)
    val calls = page.window?.calls.orEmpty()
    val rows = remember(visible, calls) { personalRows(visible, calls).asReversed() }
    val messages = remember(visible) { visible.associateBy { it.id } }
    ProtectedViewer(phone.reveals, peer.accountId, messages)
    val targets = remember(visible) { visible.filterNot { it.unavailable }.map { it.id } }
    val reactions = rememberReactions(peer.accountId, targets, page.window?.historyRevision, phone.reactions)
    val sending = ui.sending
    val canSend = !sending && !ui.loading && ui.pendingSend == null && ui.composer.valid
    LaunchedEffect(page.scrollRequest) {
        if (page.scrollRequest > 0 && rows.isNotEmpty()) {
            val index = page.scrollTarget?.let { id -> rows.indexOfFirst { it.key == id } } ?: 0
            if (index >= 0) list.scrollToItem(index)
        }
    }
    if (!ui.loading && !page.busy && !detail && !searching && picking == null && forwarding == null &&
        record == null && copying == null && erasing == null && recalling == null && phone.reveals.current == null &&
        page.messages.any { it.unread }) {
        VisibleReads(peer.accountId, page, list, phone::markVisible)
    }

    fun saveFavorite(write: suspend () -> Boolean) {
        if (saving) return
        saving = true
        actions.launch {
            try {
                notice = if (write()) R.string.favorite_saved else R.string.favorite_error
            } finally {
                saving = false
            }
        }
    }
    copying?.let { initial ->
        CopyPicker(initial, peer.accountId, page, visible, phone.clipboard, { copying = null }) { notice = it }
    }
    picking?.let { initial ->
        MessagePicker(initial, visible, close = { picking = null }) { ids ->
            picking = null
            saveFavorite { phone.favorites.saveSelection(peer.accountId, page.anchor, ids) }
        }
    }
    forwarding?.let { initial ->
        ForwardPicker(initial, peer.accountId, visible, phone.forwarding) { forwarding = null }
    }
    record?.let { id ->
        ForwardedViewer(peer.accountId, id, messages[id], phone.forwarding) { record = null }
    }
    (erasing ?: recalling)?.let { id ->
        val recall = recalling != null
        fun close() {
            erasing = null
            recalling = null
        }
        AlertDialog(
            onDismissRequest = ::close,
            title = { Text(stringResource(if (recall) R.string.recall_title else R.string.erase_title)) },
            text = { Text(stringResource(if (recall) R.string.recall_detail else R.string.erase_detail)) },
            confirmButton = {
                TextButton(enabled = !page.busy && messages[id]?.unavailable == false, onClick = {
                    close()
                    searching = false
                    if (recall) phone.recall(peer.accountId, id) else phone.eraseLocalText(peer.accountId, id)
                }) { Text(stringResource(if (recall) R.string.recall else R.string.erase_local), color = colors.destructive) }
            },
            dismissButton = { TextButton(onClick = ::close) { Text(stringResource(R.string.close)) } },
        )
    }

    Column(Modifier.fillMaxSize()) {
        Surface(color = colors.card) {
            if (searching) key(ui.lockGeneration, peer.accountId) {
                ConversationSearch(ui.loading || page.busy, phone::findMessages, phone::jumpTo,
                    ui.openingMatch, phone::consumedMatch) { searching = false }
            } else Row(Modifier.fillMaxWidth().padding(vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = phone::back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back_chats)) }
                Avatar(title, online, notes)
                Column(Modifier.weight(1f).padding(start = 12.dp)) {
                    Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold)
                    Text(if (notes) stringResource(R.string.private_notes) else if (online) stringResource(R.string.nearby) else stringResource(R.string.device_offline), color = if (online) colors.primary else colors.muted_foreground,
                        style = MaterialTheme.typography.bodySmall)
                }
                if (!notes && online) {
                    var dialing by remember(peer.accountId) { mutableStateOf(false) }
                    Box {
                        IconButton(onClick = { dialing = true }) {
                            Icon(Icons.Default.Call, stringResource(R.string.call_start))
                        }
                        DropdownMenu(expanded = dialing, onDismissRequest = { dialing = false }) {
                            for (video in listOf(false, true)) {
                                DropdownMenuItem(text = {
                                    Text(stringResource(if (video) R.string.call_video else R.string.call_audio))
                                }, onClick = {
                                    dialing = false
                                    phone.calls.dial(peer.accountId, title, video)
                                })
                            }
                        }
                    }
                }
                IconButton(onClick = { searching = true }) {
                    Icon(Icons.Default.Search, stringResource(R.string.search_chat))
                }
                IconButton(onClick = { detail = true }) {
                    Icon(Icons.Default.Info, stringResource(R.string.view_account))
                }
            }
        }
        HorizontalDivider()
        if (ui.loading || page.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (!reactions.loading && !reactions.batch.complete) {
            TextButton(onClick = { reactions.turn++ }) {
                Text(stringResource(if (reactions.batch.failed) R.string.reactions_retry else R.string.reactions_more))
            }
        }
        notice?.let { text ->
            TextButton(onClick = { notice = null }, modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(text))
            }
        }
        peer.firstUnread?.let { id ->
            TextButton(onClick = { phone.jumpTo(id) }, enabled = !ui.loading && !page.busy,
                modifier = Modifier.fillMaxWidth()) {
                Text(stringResource(R.string.first_unread, peer.unread.toInt()))
            }
        }
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list, reverseLayout = true,
            contentPadding = PaddingValues(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            items(rows, key = { it.key }) { item ->
                val row = when (item) {
                    is PersonalRow.Call -> {
                        CallLineItem(item.line)
                        return@items
                    }
                    is PersonalRow.Chat -> item.message
                }
                MessageBubble(row, row.replyTo?.let { messages[it] }, notes, page.focus == row.id,
                    phone::jumpTo, saving || page.busy, reactions.batch,
                    reveal = { row.protection?.let { phone.reveals.begin(peer.accountId, row.id, it) } },
                    openRecord = { record = row.id },
                    openFile = { phone.files.open(peer.accountId, title, row) },
                    loadSticker = { phone.files.stickerPreview(peer.accountId, row.id) },
                    followUps = phone.followUps, source = peer.accountId, translate = phone.translations,
                    copy = { copying = row.id },
                    react = { emoji, remove -> phone.react(peer.accountId, row.id, emoji, remove) },
                    recall = { recalling = row.id }, favorite = {
                        saveFavorite { phone.favorites.save(peer.accountId, row.id) }
                    }, pick = { picking = row.id }, forward = { forwarding = row.id }, erase = { erasing = row.id }) {
                    phone.edit(ui.composer.reply(row.id))
                }
            }
            if (page.hasEarlier) {
                item { TextButton(onClick = phone::earlier, enabled = !page.busy, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.older_messages)) } }
            }
            if (rows.isEmpty() && !ui.loading) item {
                Text(stringResource(R.string.encrypted), style = MaterialTheme.typography.bodySmall,
                    color = colors.muted_foreground, modifier = Modifier.padding(12.dp))
            }
        }
        if (page.anchor != null) {
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceEvenly) {
                if (page.hasLater) TextButton(onClick = phone::later, enabled = !page.busy) {
                    Text(stringResource(R.string.later_messages))
                }
                TextButton(onClick = phone::latest, enabled = !page.busy) {
                    Text(stringResource(R.string.latest_messages))
                }
            }
        }
        HorizontalDivider()
        ui.pendingSend?.let { pending ->
            key(pending.requestId) { SendReview(pending, sending, phone::resolveSend) }
        }
        ChatEditor(ui.composer, messages, ui.editable, !active && !notes, page.busy, sending, canSend,
            phone::jumpTo, phone::edit, phone::send,
            attach = { phone.files.open(peer.accountId, title, imageProtection = ui.composer.protection) },
            translate = { phone.translations.draft(peer.accountId, ui.composer, phone::edit) },
            timer = if (notes) null else TimerTarget(peer.accountId, phone.timers))
    }
    if (detail) ContactDetails(peer, phone, notes, ui.network == NetworkState.Active,
        phone.localHistory.selection(peer.accountId)) { detail = false }
}

@Composable
internal fun visibleRows(page: Timeline, reload: () -> Unit): List<Message> {
    var clock by remember(page.window, page.sampledAt) { mutableLongStateOf(SystemClock.elapsedRealtime()) }
    val visible = remember(page.window, page.sampledAt, clock) { page.visible(clock) }
    // A missed wake or slow reload must not extend a message's lifetime.
    if (page.sampledAt != 0L) LaunchedEffect(page.window, page.sampledAt, clock) {
        page.nextExpiry(clock)?.let {
            delay((it - (SystemClock.elapsedRealtime() - clock)).coerceAtLeast(0))
            clock = SystemClock.elapsedRealtime()
            reload()
        }
    }
    return visible
}

@Composable
internal fun ChatEditor(
    composer: Composer, messages: Map<String, Message>, editable: Boolean, offline: Boolean,
    paging: Boolean, sending: Boolean, canSend: Boolean, jump: (String) -> Unit,
    edit: (Composer) -> Unit, send: (ULong?) -> Unit, attach: (() -> Unit)?,
    members: (suspend () -> List<GroupMember>?)? = null, timer: TimerTarget? = null,
    translate: (() -> TranslationSource?)? = null,
) {
    val colors = LocalMeshColors.current
    val lifetime = rememberTextTimer(timer)
    val expired = deadlinePassed(composer.requestId, composer.expiresAtMs)
    val previous = composer.replyTo
    val placeholder = stringResource(R.string.message)
    Surface(color = colors.composer_surface) {
        Column(Modifier.fillMaxWidth().padding(12.dp)) {
            if (expired) {
                Text(stringResource(R.string.timer_edit), color = colors.destructive,
                    style = MaterialTheme.typography.bodySmall)
            } else ComposerOptions(composer, lifetime, editable && !sending, edit, translate)
            if (offline) Text(stringResource(R.string.offline_send),
                style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground,
                modifier = Modifier.padding(bottom = 8.dp))
            if (previous != null) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(stringResource(R.string.replying_to, messages[previous]?.preview() ?: stringResource(R.string.earlier_reply)),
                        Modifier.weight(1f).clickable(
                            enabled = !paging, onClickLabel = stringResource(R.string.jump_to_message),
                        ) { jump(previous) }, maxLines = 1, overflow = TextOverflow.Ellipsis, color = colors.primary)
                    IconButton(onClick = { edit(composer.reply(null)) }, enabled = editable) {
                        Icon(Icons.Default.Close, stringResource(R.string.cancel_reply))
                    }
                }
            }
            // Only the active group field needs a local caret. Never look up
            // members just because a synchronized draft contains an @ sign.
            var typed by remember { mutableStateOf<TextFieldValue?>(null) }
            val current = typed?.takeIf { members != null && it.text == composer.text }
            if (current == null && typed != null) SideEffect { typed = null }
            fun update(value: TextFieldValue) {
                if (!editable || value.text.encodeToByteArray().size > Composer.MAX_BYTES) return
                typed = value
                if (value.text != composer.text) edit(composer.edit(value.text))
            }
            if (current != null && members != null && editable && !paging && !sending) {
                GroupMentionBar(current, members) { name ->
                    if (typed == current) current.mention(name)?.let(::update)
                }
            }
            Row(verticalAlignment = Alignment.Bottom) {
                if (attach != null) IconButton(onClick = attach,
                    enabled = editable && !paging && !sending) {
                    Icon(Icons.Default.Add, stringResource(if (composer.protection == null)
                        R.string.file_attach else R.string.protected_photo))
                }
                Surface(Modifier.weight(1f), shape = RoundedCornerShape(22.dp), color = colors.muted) {
                    val field = Modifier.heightIn(min = 48.dp).semantics { contentDescription = placeholder }
                        .padding(horizontal = 16.dp, vertical = 12.dp)
                    val style = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground)
                    val decoration: @Composable (@Composable () -> Unit) -> Unit = { content ->
                        Box {
                            if (composer.text.isEmpty()) Text(placeholder, color = colors.muted_foreground)
                            content()
                        }
                    }
                    if (members == null) {
                        BasicTextField(composer.text, { edit(composer.edit(it)) }, modifier = field,
                            textStyle = style, enabled = editable, maxLines = 5, cursorBrush = SolidColor(colors.primary),
                            decorationBox = decoration)
                    } else {
                        val input = current ?: TextFieldValue(composer.text, TextRange(composer.text.length))
                        BasicTextField(input, ::update, modifier = field, textStyle = style, enabled = editable,
                            maxLines = 5, cursorBrush = SolidColor(colors.primary), decorationBox = decoration)
                    }
                }
                if (editable && composer.text.isNotBlank()) {
                    val code = remember(composer.text) { chatCode(composer.text) != null }
                    val label = stringResource(if (code) R.string.code_remove else R.string.code_format)
                    val next = remember(composer) { composer.toggleCode() }
                    IconButton(onClick = { next?.let(edit) }, enabled = next != null && !sending && !paging,
                        modifier = Modifier.semantics { contentDescription = label }) {
                        Text("</>", fontFamily = FontFamily.Monospace, fontWeight = FontWeight.Bold)
                    }
                } else Spacer(Modifier.width(8.dp))
                FilledIconButton(
                    onClick = {
                        if (lifetime?.ready != false && !composer.expired()) send(lifetime?.choice?.durationMs)
                    },
                    enabled = canSend && !expired && lifetime?.ready != false,
                    modifier = Modifier.size(48.dp),
                ) {
                    if (sending) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                    else Icon(Icons.AutoMirrored.Filled.Send, stringResource(R.string.send_message))
                }
            }
        }
    }
}

@Composable
private fun Message.preview() = when {
    recalled -> stringResource(R.string.message_recalled)
    protection != null -> stringResource(R.string.reveal_title)
    attachment != null -> attachment!!.sticker?.summary()
        ?: attachment!!.voiceSeconds()?.let { stringResource(R.string.voice_message, it) }
        ?: stringResource(R.string.file_card, attachment!!.name)
    forwardedCount > 0u -> stringResource(R.string.forward_record, forwardedCount.toInt())
    unavailable -> stringResource(R.string.message_unavailable)
    else -> text
}

@Composable
internal fun MessageBubble(
    message: Message, parent: Message?, notes: Boolean, focused: Boolean,
    jumpTo: (String) -> Unit, saving: Boolean, reactions: ReactionBatch = ReactionBatch(), react: ((String, Boolean) -> Unit)? = null,
    reveal: () -> Unit, openRecord: () -> Unit,
    openFile: () -> Unit, loadSticker: suspend () -> android.graphics.Bitmap?,
    followUps: FollowUpController?, source: String, translate: ChatTranslations? = null,
    copy: (() -> Unit)? = null,
    recall: (() -> Unit)? = null, favorite: (() -> Unit)? = null, pick: (() -> Unit)? = null,
    forward: (() -> Unit)? = null, erase: (() -> Unit)? = null, group: Boolean = false, reply: (() -> Unit)?,
) {
    val colors = LocalMeshColors.current
    val width = LocalConfiguration.current.screenWidthDp.dp
    val time = remember(message.sentAtMs) { DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(message.sentAtMs.toLong())) }
    val mine = message.mine
    var showActions by remember { mutableStateOf(false) }
    var translating by remember(source, message.id, message.text) { mutableStateOf<TranslationSource?>(null) }
    translating?.let { input -> TranslationDialog(input, { translating = null }) }
    val canFlag = followUps != null && message.protection == null && !message.recalled &&
        (!message.unavailable || message.attachment != null || message.forwardedCount > 0u)
    val counts = if (reactions.complete) reactions.byMessage[message.id].orEmpty() else emptyList()
    val status = stringResource(when {
        message.confirmed -> R.string.delivered
        message.inCustody -> R.string.office_awaiting
        else -> R.string.awaiting
    })
    Box(Modifier.fillMaxWidth(), contentAlignment = if (mine) Alignment.CenterEnd else Alignment.CenterStart) {
        Surface(
            modifier = Modifier.widthIn(max = width * 0.78f)
                .combinedClickable(enabled = !message.recalled &&
                    (message.protection != null || message.forwardedCount > 0u || message.attachment != null ||
                        !group || reply != null || canFlag),
                    onLongClickLabel = stringResource(R.string.actions),
                    onLongClick = if (!message.unavailable || canFlag) ({ showActions = true }) else null,
                    onClickLabel = when {
                        message.protection != null -> stringResource(checkNotNull(message.protection).action())
                        message.forwardedCount > 0u || message.attachment != null -> message.preview()
                        else -> stringResource(R.string.actions)
                    }) {
                    when {
                        message.protection != null -> reveal()
                        message.attachment != null -> openFile()
                        message.forwardedCount > 0u -> openRecord()
                        else -> showActions = true
                    }
                },
            color = if (mine) colors.bubble_own else colors.card,
            contentColor = if (mine) colors.bubble_own_foreground else colors.foreground,
            border = if (focused) BorderStroke(2.dp, colors.primary) else null,
            shape = RoundedCornerShape(17.dp, 17.dp, if (mine) 4.dp else 17.dp, if (mine) 17.dp else 4.dp),
        ) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 9.dp)) {
                message.author?.let { author ->
                    Text(author, color = colors.primary, style = MaterialTheme.typography.labelMedium,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(bottom = 4.dp))
                }
                message.replyTo?.takeUnless { message.recalled }?.let { id ->
                    Text(parent?.preview() ?: stringResource(R.string.earlier_message),
                        modifier = Modifier.clickable(onClickLabel = stringResource(R.string.jump_to_message)) { jumpTo(id) }
                            .padding(vertical = 6.dp), fontWeight = FontWeight.Medium, color = colors.primary,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall)
                    Spacer(Modifier.height(4.dp))
                }
                val code = remember(message.unavailable, message.text) {
                    if (message.unavailable) null else chatCode(message.text)
                }
                val sticker = message.attachment?.sticker
                val protection = message.protection
                if (protection != null && !message.recalled) {
                    Text(stringResource(R.string.reveal_title), style = MaterialTheme.typography.labelMedium)
                    Text(stringResource(protection.action()), fontWeight = FontWeight.Medium, color = colors.primary)
                } else if (sticker != null && !message.recalled) {
                    ChatSticker(sticker, message.id, loadSticker)
                } else if (code == null) {
                    Text(message.preview(), fontSize = 16.sp, lineHeight = 23.sp)
                } else {
                    Text(code.language.ifEmpty { stringResource(R.string.code_label) },
                        color = colors.muted_foreground, style = MaterialTheme.typography.labelMedium)
                    Text(code.body, fontFamily = FontFamily.Monospace, fontSize = 14.sp, lineHeight = 20.sp)
                }
                if (!message.unavailable && counts.isNotEmpty()) {
                    Text(counts.joinToString("   ") { it.emoji + " " + it.count + if (it.mine) " ✓" else "" },
                        color = colors.primary, style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.padding(top = 6.dp))
                }
                Row(Modifier.align(Alignment.End).padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                    if (message.expiresInMs != null && !message.recalled) {
                        Text(stringResource(R.string.timer_badge), color = colors.muted_foreground, fontSize = 12.sp)
                        Spacer(Modifier.width(4.dp))
                    }
                    Text(time, color = colors.muted_foreground, fontSize = 12.sp)
                    if (mine && !notes && !group && !message.recalled) {
                        Spacer(Modifier.width(4.dp))
                        if (message.confirmed) Icon(Icons.Default.Check, status, Modifier.size(15.dp), tint = colors.primary)
                        else Text(stringResource(if (message.inCustody) R.string.office_held else R.string.pending),
                            fontSize = 12.sp, color = colors.muted_foreground)
                    }
                }
            }
        }
        DropdownMenu(expanded = showActions && !message.recalled, onDismissRequest = { showActions = false }) {
            if (react != null && reactions.complete && !message.unavailable) {
                reactions.choices.chunked(4).forEach { choices ->
                    Row(Modifier.padding(horizontal = 8.dp)) {
                        choices.forEach { emoji ->
                            val remove = counts.any { it.emoji == emoji && it.mine }
                            val label = stringResource(if (remove) R.string.reaction_remove else R.string.reaction_add, emoji)
                            IconButton(enabled = !saving, onClick = {
                                showActions = false
                                react(emoji, remove)
                            }, modifier = Modifier.semantics { contentDescription = label }) {
                                Text(emoji + if (remove) "✓" else "")
                            }
                        }
                    }
                }
                HorizontalDivider()
            }
            if (mine && !notes && !group) Text(status, modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                color = colors.muted_foreground, style = MaterialTheme.typography.bodySmall)
            if (reply != null) DropdownMenuItem(text = { Text(stringResource(R.string.reply)) }, onClick = {
                showActions = false
                reply()
            })
            if (canFlag) {
                FollowUpAction(followUps, uniffi.mesh_talk_mobile.FollowUpRef(source, message.id), !saving) {
                    showActions = false
                }
            }
            if (translate != null && message.translatable()) DropdownMenuItem(
                text = { Text(stringResource(R.string.translate)) }, enabled = !saving,
                onClick = { showActions = false; translating = translate.message(source, message) },
            )
            if (copy != null && message.copyable()) DropdownMenuItem(
                text = { Text(stringResource(R.string.copy_messages)) }, enabled = !saving,
                onClick = { showActions = false; copy() },
            )
            if (favorite != null && !message.unavailable) DropdownMenuItem(
                text = { Text(stringResource(R.string.favorite_add)) }, enabled = !saving,
                onClick = { showActions = false; favorite() },
            )
            if (pick != null && !message.unavailable) DropdownMenuItem(
                text = { Text(stringResource(R.string.favorite_many)) }, enabled = !saving,
                onClick = { showActions = false; pick() },
            )
            if (forward != null && !message.unavailable) DropdownMenuItem(
                text = { Text(stringResource(R.string.forward_messages)) }, enabled = !saving,
                onClick = { showActions = false; forward() },
            )
            if (erase != null && !message.unavailable) DropdownMenuItem(
                text = { Text(stringResource(R.string.erase_local), color = colors.destructive) },
                enabled = !saving, onClick = { showActions = false; erase() },
            )
            if (recall != null && mine && !message.unavailable) DropdownMenuItem(
                text = { Text(stringResource(R.string.recall), color = colors.destructive) },
                enabled = !saving, onClick = { showActions = false; recall() },
            )
        }
    }
}
