package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.HistoryStorage

internal enum class HistoryUnit(val factor: UInt, val label: Int) {
    Days(86400u, R.string.temp_days), Hours(3600u, R.string.temp_hours),
    Minutes(60u, R.string.temp_minutes), Seconds(1u, R.string.retention_seconds),
}

internal data class HistoryPeriod(val count: String, val unit: HistoryUnit?) {
    val seconds: UInt? get() {
        val scale = unit ?: return 0u
        val number = count.toUIntOrNull() ?: return null
        if (number == 0u || number > UInt.MAX_VALUE / scale.factor) return null
        return number * scale.factor
    }

    companion object {
        fun from(seconds: UInt): HistoryPeriod {
            if (seconds == 0u) return HistoryPeriod("", null)
            val unit = HistoryUnit.entries.first { seconds % it.factor == 0u }
            return HistoryPeriod((seconds / unit.factor).toString(), unit)
        }
    }
}

internal fun shorterHistory(before: UInt, next: UInt) = next != 0u && (before == 0u || next < before)

@Composable
private fun HistoryPeriod.label(): String =
    if (unit == null) stringResource(R.string.retention_forever) else count + " " + stringResource(unit.label)

private val choices = listOf(0u, 1u, 7u, 30u, 90u).map { HistoryPeriod.from(it * 86400u) }

@Composable
private fun HistoryOptions(value: HistoryPeriod, enabled: Boolean, change: (HistoryPeriod) -> Unit) {
    var custom by remember { mutableStateOf(value !in choices) }
    var menu by remember { mutableStateOf(false) }
    var units by remember { mutableStateOf(false) }
    Text(stringResource(R.string.retention_setting), style = MaterialTheme.typography.titleSmall)
    Box {
        OutlinedButton(onClick = { menu = true }, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
            Text(if (custom) stringResource(R.string.retention_custom) else value.label())
        }
        DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
            choices.forEach { option ->
                DropdownMenuItem(text = { Text(option.label()) }, onClick = {
                    menu = false
                    custom = false
                    change(option)
                })
            }
            DropdownMenuItem(text = { Text(stringResource(R.string.retention_custom)) }, onClick = {
                menu = false
                custom = true
                if (value.unit == null) change(HistoryPeriod("", HistoryUnit.Days))
            })
        }
    }
    if (custom && value.unit != null) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            OutlinedTextField(value.count, { amount ->
                if (amount.length <= 10 && amount.all { it in '0'..'9' }) change(value.copy(count = amount))
            }, label = { Text(stringResource(R.string.retention_setting)) },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
                modifier = Modifier.weight(1f), enabled = enabled, singleLine = true)
            Box {
                TextButton(onClick = { units = true }, enabled = enabled) { Text(stringResource(value.unit.label)) }
                DropdownMenu(expanded = units, onDismissRequest = { units = false }) {
                    HistoryUnit.entries.forEach { unit ->
                        DropdownMenuItem(text = { Text(stringResource(unit.label)) }, onClick = {
                            units = false
                            change(value.copy(unit = unit))
                        })
                    }
                }
            }
        }
        if (value.seconds == null) Text(stringResource(R.string.retention_invalid),
            color = LocalMeshColors.current.destructive)
    }
}

@Composable
internal fun HistorySettings(store: HistoryMaintenance, close: () -> Unit) {
    var current by remember { mutableStateOf<HistoryStorage?>(null) }
    var value by remember { mutableStateOf(HistoryPeriod.from(0u)) }
    var confirm by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(true) }
    var failed by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    LaunchedEffect(store) {
        val loaded = store.load()
        current = loaded
        if (loaded == null) failed = true else value = HistoryPeriod.from(loaded.seconds)
        busy = false
    }
    val before = current
    val seconds = value.seconds
    val enabled = !busy && !failed && before != null && seconds != null &&
        (before.seconds != seconds || before.cleanupPending)
    val cancel = { if (!busy) { if (confirm) confirm = false else close() } }
    AlertDialog(
        onDismissRequest = cancel,
        title = { Text(if (confirm) stringResource(R.string.retention_confirm, value.label())
            else stringResource(R.string.history_settings)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (confirm) Text(stringResource(R.string.retention_warning))
                else if (before != null) {
                    Text(stringResource(R.string.retention_scope))
                    HistoryOptions(value, !busy && !failed) { value = it }
                    if (before.cleanupPending) Text(stringResource(R.string.retention_pending))
                    before.profileBytes?.let { bytes ->
                        HorizontalDivider()
                        Text(stringResource(R.string.retention_size, (bytes / 1024uL).toLong()))
                        Text(stringResource(R.string.retention_size_scope), style = MaterialTheme.typography.bodySmall)
                    }
                }
                if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (failed) Text(stringResource(R.string.retention_error), color = LocalMeshColors.current.destructive)
            }
        },
        confirmButton = {
            TextButton(enabled = enabled, onClick = {
                if (busy || seconds == null || before == null) return@TextButton
                if (!confirm && shorterHistory(before.seconds, seconds)) {
                    confirm = true
                } else {
                    busy = true
                    scope.launch {
                        val clean = store.save(before.seconds, seconds)
                        confirm = false
                        when (clean) {
                            true -> close()
                            false -> {
                                current = before.copy(seconds = seconds, cleanupPending = true)
                                value = HistoryPeriod.from(seconds)
                            }
                            null -> failed = true
                        }
                        busy = false
                    }
                }
            }) {
                if (confirm) Text(stringResource(R.string.retention_apply), color = LocalMeshColors.current.destructive)
                else Text(stringResource(R.string.save))
            }
        },
        dismissButton = {
            TextButton(enabled = !busy, onClick = cancel) {
                Text(stringResource(if (failed) R.string.close else R.string.cancel))
            }
        },
    )
}
