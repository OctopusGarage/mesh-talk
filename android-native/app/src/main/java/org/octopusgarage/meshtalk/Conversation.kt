package org.octopusgarage.meshtalk

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Info
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.mesh_talk_mobile.Message
import java.text.DateFormat
import java.util.Date

@Composable
internal fun Conversation(ui: PhoneState, phone: PhoneModel) {
    val peer = ui.peer ?: return
    val colors = LocalMeshColors.current
    var detail by remember(peer.accountId) { mutableStateOf(false) }
    val list = rememberLazyListState()
    val notes = peer.accountId == ui.me?.accountId
    val title = if (notes) stringResource(R.string.message_self) else peer.name
    val placeholder = stringResource(R.string.message)
    val active = ui.network == NetworkState.Active
    val online = peer.nearby && active
    val messages = remember(ui.messages) { ui.messages.associateBy { it.id } }
    val previous = ui.composer.replyTo
    val sending = ui.sending
    val canSend = !sending && ui.composer.valid && (active || notes)

    Column(Modifier.fillMaxSize()) {
        Surface(color = colors.card) {
            Row(Modifier.fillMaxWidth().padding(vertical = 9.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = phone::back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.back_chats)) }
                Avatar(title, online, notes)
                Column(Modifier.weight(1f).padding(start = 12.dp)) {
                    Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, fontWeight = FontWeight.SemiBold)
                    Text(if (notes) stringResource(R.string.private_notes) else if (online) stringResource(R.string.nearby) else stringResource(R.string.device_offline), color = if (online) colors.primary else colors.muted_foreground,
                        style = MaterialTheme.typography.bodySmall)
                }
                IconButton(onClick = { if (notes) phone.linking.showDevices() else detail = true }) {
                    Icon(Icons.Default.Info, if (notes) stringResource(R.string.linked_devices) else stringResource(R.string.view_account))
                }
            }
        }
        HorizontalDivider()
        if (ui.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
        LazyColumn(Modifier.weight(1f).fillMaxWidth(), state = list, reverseLayout = true,
            contentPadding = PaddingValues(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            items(ui.messages.asReversed(), key = { it.id }) { row ->
                MessageBubble(row, row.replyTo?.let { messages[it] }, notes) {
                    phone.edit(ui.composer.reply(row.id))
                }
            }
            if (ui.messages.size >= ui.limit && ui.limit < 160) {
                item { TextButton(onClick = phone::older, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.older_messages)) } }
            }
            if (ui.messages.isEmpty() && !ui.loading) item {
                Text(stringResource(R.string.encrypted), style = MaterialTheme.typography.bodySmall,
                    color = colors.muted_foreground, modifier = Modifier.padding(12.dp))
            }
        }
        HorizontalDivider()
        Surface(color = colors.composer_surface) {
            Column(Modifier.fillMaxWidth().padding(12.dp)) {
                if (!active && !notes) Text(stringResource(R.string.offline_send),
                    style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground,
                    modifier = Modifier.padding(bottom = 8.dp))
                if (previous != null) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(stringResource(R.string.replying_to, messages[previous]?.preview() ?: stringResource(R.string.earlier_reply)),
                            Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis, color = colors.primary)
                        IconButton(onClick = { phone.edit(ui.composer.reply(null)) }) {
                            Icon(Icons.Default.Close, stringResource(R.string.cancel_reply))
                        }
                    }
                }
                Row(verticalAlignment = Alignment.Bottom) {
                    Surface(Modifier.weight(1f), shape = RoundedCornerShape(22.dp), color = colors.muted) {
                        BasicTextField(
                            value = ui.composer.text, onValueChange = { phone.edit(ui.composer.edit(it)) },
                            textStyle = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground),
                            enabled = !ui.loading && !sending, maxLines = 5, cursorBrush = SolidColor(colors.primary),
                            modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = placeholder }
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            decorationBox = { field ->
                                Box {
                                    if (ui.composer.text.isEmpty()) Text(placeholder, color = colors.muted_foreground)
                                    field()
                                }
                            },
                        )
                    }
                    Spacer(Modifier.width(8.dp))
                    FilledIconButton(onClick = phone::send, enabled = canSend, modifier = Modifier.size(48.dp)) {
                        if (sending) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp)
                        else Icon(Icons.AutoMirrored.Filled.Send, stringResource(R.string.send_message))
                    }
                }
            }
        }
    }
    if (detail) AlertDialog(
        onDismissRequest = { detail = false },
        title = { Text(title) },
        text = { SelectionContainer { Text(peer.accountId, fontFamily = FontFamily.Monospace) } },
        confirmButton = { TextButton(onClick = { detail = false }) { Text(stringResource(R.string.close)) } },
    )
}

@Composable
private fun Message.preview() = if (unavailable) stringResource(R.string.message_unavailable) else text

@Composable
private fun MessageBubble(message: Message, parent: Message?, notes: Boolean, reply: () -> Unit) {
    val colors = LocalMeshColors.current
    val width = LocalConfiguration.current.screenWidthDp.dp
    val time = remember(message.sentAtMs) { DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(message.sentAtMs.toLong())) }
    val mine = message.mine
    var showActions by remember { mutableStateOf(false) }
    val status = if (message.confirmed) stringResource(R.string.delivered) else stringResource(R.string.awaiting)
    Box(Modifier.fillMaxWidth(), contentAlignment = if (mine) Alignment.CenterEnd else Alignment.CenterStart) {
        Surface(
            modifier = Modifier.widthIn(max = width * 0.78f)
                .clickable(onClickLabel = stringResource(R.string.actions)) { showActions = true },
            color = if (mine) colors.bubble_own else colors.card,
            contentColor = if (mine) colors.bubble_own_foreground else colors.foreground,
            shape = RoundedCornerShape(17.dp, 17.dp, if (mine) 4.dp else 17.dp, if (mine) 17.dp else 4.dp),
        ) {
            Column(Modifier.padding(horizontal = 14.dp, vertical = 9.dp)) {
                if (message.replyTo != null) {
                    Text(parent?.preview() ?: stringResource(R.string.earlier_message), fontWeight = FontWeight.Medium, color = colors.primary,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodySmall)
                    Spacer(Modifier.height(4.dp))
                }
                Text(message.preview(), fontSize = 16.sp, lineHeight = 23.sp)
                Row(Modifier.align(Alignment.End).padding(top = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(time, color = colors.muted_foreground, fontSize = 12.sp)
                    if (mine && !notes) {
                        Spacer(Modifier.width(4.dp))
                        if (message.confirmed) Icon(Icons.Default.Check, status, Modifier.size(15.dp), tint = colors.primary)
                        else Text(stringResource(R.string.pending), fontSize = 12.sp, color = colors.muted_foreground)
                    }
                }
            }
        }
        DropdownMenu(expanded = showActions, onDismissRequest = { showActions = false }) {
            if (mine && !notes) Text(status, modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                color = colors.muted_foreground, style = MaterialTheme.typography.bodySmall)
            DropdownMenuItem(text = { Text(stringResource(R.string.reply)) }, onClick = {
                showActions = false
                reply()
            })
        }
    }
}
