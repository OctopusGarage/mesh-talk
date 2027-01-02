package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.OfficePolicy
import uniffi.mesh_talk_mobile.OfficeSummary
import uniffi.mesh_talk_mobile.PhoneIdentity

internal fun noOfficeAccess() = OfficePolicy(false, false, false, false, emptyList(), false, null)

@Composable
internal fun PostOffices(me: PhoneIdentity, phone: PhoneModel) {
    var opened by remember(me.deviceId) { mutableStateOf(false) }
    TextButton(onClick = { opened = true }) {
        Text(stringResource(if (me.offices.enabled) R.string.office_active else R.string.office_title))
    }
    if (!opened) return
    var policy by remember(me.offices) { mutableStateOf(me.offices) }
    var offices by remember { mutableStateOf<List<OfficeSummary>?>(null) }
    var loading by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(Unit) {
        offices = phone.availableOffices()
        loading = false
    }
    AlertDialog(
        onDismissRequest = { if (!busy) opened = false },
        title = { Text(stringResource(R.string.office_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text(stringResource(R.string.office_detail))
                OfficeSwitch(R.string.office_enable, policy.enabled, !busy) {
                    policy = noOfficeAccess().copy(enabled = it)
                }
                if (policy.enabled) {
                    OfficeSwitch(R.string.office_send, policy.send, !busy) {
                        policy = policy.copy(send = it, callSignals = it && policy.callSignals,
                            conferenceHost = if (it) policy.conferenceHost else null, callIssuers = if (it) policy.callIssuers else emptyList())
                    }
                    OfficeSwitch(R.string.office_receive, policy.receive, !busy) { policy = policy.copy(receive = it, callSignals = it && policy.callSignals,
                            conferenceHost = if (it) policy.conferenceHost else null) }
                    OfficeSwitch(R.string.office_discover, policy.introductions, !busy) {
                        policy = policy.copy(introductions = it, callSignals = it && policy.callSignals,
                            conferenceHost = if (it) policy.conferenceHost else null)
                    }
                    if (me.routed && policy.send && policy.receive && policy.introductions) {
                        Text(stringResource(R.string.meeting_routes_detail))
                        OfficeSwitch(R.string.call_signals, policy.callSignals, !busy) {
                            policy = policy.copy(callSignals = it, conferenceHost = if (it) policy.conferenceHost else null)
                        }
                    }
                }
                Text(stringResource(R.string.office_nearby), style = MaterialTheme.typography.titleSmall,
                    modifier = Modifier.padding(vertical = 10.dp))
                val snapshot = offices
                when {
                    loading -> LinearProgressIndicator(Modifier.fillMaxWidth())
                    snapshot == null -> Text(stringResource(R.string.office_error))
                    snapshot.isEmpty() -> Text(stringResource(R.string.office_none))
                    else -> {
                        val canChoose = me.routed && policy.enabled && policy.send
                        if (canChoose) Text(stringResource(R.string.call_relay_detail))
                        snapshot.forEach { office ->
                            IdentityText(office.name, office.deviceId)
                            if (canChoose) {
                                val selected = office.deviceId in policy.callIssuers
                                OfficeSwitch(R.string.call_relay_enable, selected,
                                    !busy && (selected || policy.callIssuers.size < 2)) { enabled ->
                                    val pins = if (enabled) policy.callIssuers + office.deviceId
                                        else policy.callIssuers - office.deviceId
                                    policy = policy.copy(callIssuers = pins)
                                }
                                if (policy.callSignals) {
                                    OfficeSwitch(R.string.meeting_distributor, policy.conferenceHost == office.deviceId, !busy) {
                                        policy = policy.copy(conferenceHost = if (it) office.deviceId else null)
                                    }
                                }
                            }
                        }
                    }
                }
                policy.conferenceHost?.takeIf { chosen -> snapshot?.none { it.deviceId == chosen } != false }?.let { host ->
                    IdentityText(stringResource(R.string.meeting_distributor), host)
                    OfficeSwitch(R.string.meeting_distributor, true, !busy) {
                        policy = policy.copy(conferenceHost = null)
                    }
                }
                if (policy.callIssuers.isNotEmpty()) {
                    for (id in policy.callIssuers) {
                        if (snapshot?.none { it.deviceId == id } != false) {
                            IdentityText(stringResource(R.string.call_relay_enable), id)
                        }
                    }
                    TextButton(enabled = !busy, onClick = { policy = policy.copy(callIssuers = emptyList()) }) {
                        Text(stringResource(R.string.call_relay_clear))
                    }
                }
                if (failed) Text(stringResource(R.string.office_error), color = MaterialTheme.colorScheme.error)
            }
        },
        confirmButton = {
            TextButton(enabled = !busy && policy != me.offices, onClick = {
                busy = true
                scope.launch {
                    try {
                        failed = !phone.setOfficePolicy(policy)
                        if (!failed) opened = false
                    } finally {
                        busy = false
                    }
                }
            }) { Text(stringResource(R.string.save)) }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = { opened = false }) { Text(stringResource(R.string.cancel)) }
        },
    )
}

@Composable
private fun OfficeSwitch(label: Int, checked: Boolean, enabled: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
        .toggleable(checked, enabled = enabled, role = Role.Switch, onValueChange = change),
        verticalAlignment = Alignment.CenterVertically) {
        Text(stringResource(label), Modifier.weight(1f).padding(end = 8.dp))
        Switch(checked = checked, enabled = enabled, onCheckedChange = null)
    }
}
