package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.ContactAccess
import uniffi.mesh_talk_mobile.PermissionAction
import uniffi.mesh_talk_mobile.PermissionReview
import uniffi.mesh_talk_mobile.Person
import uniffi.mesh_talk_mobile.PersonalPolicy
import uniffi.mesh_talk_mobile.ReplyAccess

internal val ContactAccess.status get() = when {
    blocked -> R.string.privacy_blocked
    reply == ReplyAccess.MANUAL -> R.string.privacy_manual
    reply == ReplyAccess.INITIATED -> R.string.privacy_initiated
    else -> R.string.privacy_default
}

internal fun ContactAccess.canEditReply(connected: Boolean) = reply != null || connected && !blocked

internal fun PersonalPolicy.review(id: String?) = PermissionReview(
    accountId, deviceId, approvedOnly, id?.let { target ->
        rules.firstOrNull { it.accountId == target }?.copy() ?: ContactAccess(target, "", null, false)
    },
)

internal class PersonalPermissions(
    private val access: MessageAccess,
    private val active: () -> Boolean,
) {
    suspend fun load() = if (active()) access(false) { it.personalPolicy() } else null

    suspend fun apply(review: PermissionReview, action: PermissionAction, enabled: Boolean) =
        if (active()) access(true) { it.updatePersonalPermission(review, action, enabled) } else null
}

private enum class AccessChange(val action: PermissionAction, val enabled: Boolean, val title: Int, val body: Int) {
    Only(PermissionAction.APPROVED_ONLY, true, R.string.privacy_only, R.string.privacy_only_detail),
    All(PermissionAction.APPROVED_ONLY, false, R.string.privacy_all, R.string.privacy_all_detail),
    Block(PermissionAction.BLOCK, true, R.string.privacy_block, R.string.privacy_block_detail),
    Unblock(PermissionAction.BLOCK, false, R.string.privacy_unblock, R.string.privacy_unblock_detail),
    Grant(PermissionAction.REPLY, true, R.string.privacy_grant, R.string.privacy_grant_detail),
    Revoke(PermissionAction.REPLY, false, R.string.privacy_revoke, R.string.privacy_revoke_detail),
}

@Composable
internal fun PermissionDialog(
    store: PersonalPermissions,
    connected: Boolean,
    peer: Person? = null,
    close: () -> Unit,
) {
    var policy by remember { mutableStateOf<PersonalPolicy?>(null) }
    var busy by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    var target by remember { mutableStateOf(peer?.accountId) }
    var pending by remember { mutableStateOf<AccessChange?>(null) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(store) {
        policy = store.load()
        failed = policy == null
        busy = false
    }
    val current = policy
    val review = remember(current, target) { current?.review(target) }
    val selected = review?.contact
    val confirm = pending
    val back = {
        if (!busy) when {
            failed -> close()
            pending != null -> pending = null
            target != null && peer == null -> target = null
            else -> close()
        }
    }
    AlertDialog(
        onDismissRequest = back,
        title = { Text(stringResource(confirm?.title ?: R.string.privacy_title)) },
        text = {
            key(target, confirm) {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                    if (failed) Text(stringResource(R.string.privacy_error), color = LocalMeshColors.current.destructive)
                    else if (current != null) {
                        if (selected != null) {
                            IdentityText(peer?.name ?: selected.name.ifBlank { stringResource(R.string.view_account) },
                                selected.accountId)
                        }
                        if (confirm != null) Text(stringResource(confirm.body))
                        else if (selected != null) {
                            ContactRules(selected, connected) { pending = it }
                        } else {
                            Text(stringResource(R.string.privacy_scope))
                            ChoiceRow(stringResource(R.string.privacy_only), current.approvedOnly, !busy) {
                                pending = if (it) AccessChange.Only else AccessChange.All
                            }
                            Text(stringResource(R.string.privacy_only_detail), style = MaterialTheme.typography.bodySmall)
                            PermissionList(current) { target = it }
                        }
                    }
                }
            }
        },
        confirmButton = {
            if (confirm != null && review != null && !failed) {
                TextButton(enabled = !busy && (confirm != AccessChange.Grant || connected), onClick = {
                    if (!busy) {
                        busy = true
                        scope.launch {
                            val updated = store.apply(review, confirm.action, confirm.enabled)
                            failed = updated == null
                            policy = updated
                            pending = null
                            busy = false
                        }
                    }
                }) { Text(stringResource(confirm.title)) }
            }
        },
        dismissButton = {
            val label = when {
                failed -> R.string.close
                confirm != null -> R.string.cancel
                target != null && peer == null -> R.string.back
                else -> R.string.close
            }
            TextButton(enabled = !busy, onClick = back) { Text(stringResource(label)) }
        },
    )
}

@Composable
private fun ContactRules(row: ContactAccess, connected: Boolean, choose: (AccessChange) -> Unit) {
    Text(stringResource(row.status), style = MaterialTheme.typography.titleSmall)
    val approval = if (row.reply != null) AccessChange.Revoke else AccessChange.Grant
    val block = if (row.blocked) AccessChange.Unblock else AccessChange.Block
    if (row.canEditReply(connected)) {
        OutlinedButton(onClick = { choose(approval) }, modifier = Modifier.fillMaxWidth()) {
            Text(stringResource(approval.title))
        }
    } else if (!row.blocked) Text(stringResource(R.string.privacy_offline))
    OutlinedButton(onClick = { choose(block) }, modifier = Modifier.fillMaxWidth()) {
        Text(stringResource(block.title), color = LocalMeshColors.current.destructive)
    }
    Text(stringResource(R.string.privacy_scope), style = MaterialTheme.typography.bodySmall)
}

private const val PAGE = 12

@Composable
private fun PermissionList(policy: PersonalPolicy, select: (String) -> Unit) {
    var query by remember { mutableStateOf("") }
    var start by remember(policy, query) { mutableIntStateOf(0) }
    val filtered = remember(policy, query) {
        val term = query.trim()
        policy.rules.filter { it.accountId.contains(term, true) || it.name.contains(term, true) }
            .sortedByDescending { it.blocked }
    }
    if (policy.rules.isNotEmpty()) OutlinedTextField(
        query, { if (it.length <= 256) query = it }, label = { Text(stringResource(R.string.privacy_lookup)) },
        singleLine = true, modifier = Modifier.fillMaxWidth(),
    )
    if (filtered.isEmpty()) Text(stringResource(R.string.privacy_no_rules))
    val end = minOf(start + PAGE, filtered.size)
    if (filtered.size > PAGE) {
        Text(stringResource(R.string.page_range, start + 1, end, filtered.size))
        Row {
            TextButton(enabled = start > 0, onClick = { start -= PAGE }) { Text(stringResource(R.string.previous_page)) }
            TextButton(enabled = end < filtered.size, onClick = { start += PAGE }) { Text(stringResource(R.string.next_page)) }
        }
    }
    for (row in filtered.subList(start, end)) {
        TextButton(onClick = { select(row.accountId) }, modifier = Modifier.fillMaxWidth()) {
            Column(Modifier.fillMaxWidth()) {
                if (row.name.isNotBlank()) Text(row.name, maxLines = 2)
                Text(row.accountId, style = MaterialTheme.typography.bodySmall)
                Text(stringResource(row.status), style = MaterialTheme.typography.bodySmall)
            }
        }
    }
}
