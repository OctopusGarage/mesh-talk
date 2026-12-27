package org.octopusgarage.meshtalk

import android.app.DatePickerDialog
import android.app.TimePickerDialog
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import java.text.DateFormat
import java.util.Calendar
import java.util.Date
import uniffi.mesh_talk_mobile.TemporaryRule
import uniffi.mesh_talk_mobile.TemporaryWindow

internal enum class TimeUnitChoice(val factor: Int, val label: Int) {
    DAYS(1440, R.string.temp_days), HOURS(60, R.string.temp_hours), MINUTES(1, R.string.temp_minutes)
}

internal data class Interval(val count: String, val unit: TimeUnitChoice) {
    fun minutes(): UInt? = count.toIntOrNull()?.takeIf { it in 1..(525600 / unit.factor) }
        ?.let { (it * unit.factor).toUInt() }

    companion object {
        fun from(minutes: UInt): Interval {
            val scale = TimeUnitChoice.entries.first { minutes % it.factor.toUInt() == 0u }
            return Interval((minutes / scale.factor.toUInt()).toString(), scale)
        }
    }
}

internal enum class LifetimeMode(val label: Int) {
    IDLE(R.string.temp_idle), FIXED(R.string.temp_duration), UNTIL(R.string.temp_until)
}

internal data class LifetimeInput(
    val mode: LifetimeMode, val length: Interval, val capped: Boolean, val limit: Interval, val until: Long,
) {
    fun rule(now: Long): TemporaryRule? {
        if (mode == LifetimeMode.UNTIL) {
            return if (until > now && until - now <= 365L * 86400000)
                TemporaryRule(null, null, until.toULong()) else null
        }
        val minutes = length.minutes() ?: return null
        if (mode == LifetimeMode.FIXED) return TemporaryRule(null, minutes, null)
        val cap = if (capped) limit.minutes()?.takeIf { it >= minutes } ?: return null else null
        return TemporaryRule(minutes, cap, null)
    }

    companion object {
        fun open(rule: TemporaryRule?, now: Long): LifetimeInput {
            val mode = when {
                rule?.untilMs != null -> LifetimeMode.UNTIL
                rule?.durationMinutes != null && rule.idleMinutes == null -> LifetimeMode.FIXED
                else -> LifetimeMode.IDLE
            }
            val cap = rule?.durationMinutes?.takeIf { mode == LifetimeMode.IDLE }
            return LifetimeInput(mode, Interval.from(rule?.idleMinutes ?: rule?.durationMinutes ?: 4320u),
                cap != null, Interval.from(cap ?: 43200u), rule?.untilMs?.toLong() ?: (now / 60000 + 1440) * 60000)
        }
    }
}

internal fun localDateTime(millis: Long): String =
    DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(millis))

@Composable
internal fun TemporaryNotice(window: TemporaryWindow, beforeJoin: Boolean) {
    val detail = buildList {
        add(stringResource(R.string.temp_expires, localDateTime(window.expiresAtMs.toLong())))
        window.idleMs?.let { idle ->
            val interval = Interval.from((idle / 60000uL).toUInt())
            add(stringResource(R.string.temp_idle_rule, interval.count + " " + stringResource(interval.unit.label)))
            window.hardDeadlineMs?.let {
                add(stringResource(R.string.temp_cap) + " " + localDateTime(it.toLong()))
            }
        }
        add(stringResource(if (beforeJoin) R.string.temp_notice else R.string.temp_draft))
    }
    Text(detail.joinToString(" · "), style = MaterialTheme.typography.bodySmall,
        color = LocalMeshColors.current.muted_foreground, modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
}

@Composable
private fun IntervalEditor(value: Interval, label: Int, update: (Interval) -> Unit) {
    var menu by remember { mutableStateOf(false) }
    Row(verticalAlignment = Alignment.CenterVertically) {
        OutlinedTextField(value.count, { text ->
            if (text.length <= 6 && text.all { it in '0'..'9' }) update(value.copy(count = text))
        }, label = { Text(stringResource(label)) }, modifier = Modifier.weight(1f), singleLine = true,
            keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number))
        Box {
            TextButton(onClick = { menu = true }) { Text(stringResource(value.unit.label)) }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(text = { Text(stringResource(R.string.temp_unit)) }, enabled = false, onClick = {})
                TimeUnitChoice.entries.forEach { unit ->
                    DropdownMenuItem(text = { Text(stringResource(unit.label)) }, onClick = {
                        update(value.copy(unit = unit))
                        menu = false
                    })
                }
            }
        }
    }
}

@Composable
private fun UntilPicker(value: Long, update: (Long) -> Unit) {
    val context = LocalContext.current
    var date by remember { mutableStateOf(false) }
    var day by remember { mutableStateOf<Calendar?>(null) }
    TextButton(onClick = { date = true }) { Text(localDateTime(value)) }
    if (date) DisposableEffect(context, value) {
        val current = Calendar.getInstance().apply { timeInMillis = value }
        val dialog = DatePickerDialog(context, { _, year, month, dayOfMonth ->
            day = current.apply { set(year, month, dayOfMonth) }
            date = false
        }, current.get(Calendar.YEAR), current.get(Calendar.MONTH), current.get(Calendar.DAY_OF_MONTH))
        dialog.setOnCancelListener { date = false }
        dialog.show()
        onDispose { dialog.dismiss() }
    }
    val chosen = day
    if (chosen != null) DisposableEffect(context, chosen) {
        val dialog = TimePickerDialog(context, { _, hour, minute ->
            val picked = Calendar.getInstance().apply {
                clear()
                set(chosen.get(Calendar.YEAR), chosen.get(Calendar.MONTH), chosen.get(Calendar.DAY_OF_MONTH), hour, minute)
            }
            update(picked.timeInMillis)
            day = null
        }, chosen.get(Calendar.HOUR_OF_DAY), chosen.get(Calendar.MINUTE), android.text.format.DateFormat.is24HourFormat(context))
        dialog.setOnCancelListener { day = null }
        dialog.show()
        onDispose { dialog.dismiss() }
    }
}

@Composable
internal fun TemporaryOptions(current: TemporaryRule?, close: () -> Unit, choose: (TemporaryRule?) -> Unit) {
    var input by remember { mutableStateOf(LifetimeInput.open(current, System.currentTimeMillis())) }
    var checked by remember(input) { mutableLongStateOf(System.currentTimeMillis()) }
    val valid = input.rule(checked) != null
    AlertDialog(onDismissRequest = close, title = { Text(stringResource(R.string.temp_settings)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                LifetimeMode.entries.forEach { mode ->
                    val selected = mode == input.mode
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .selectable(selected, role = Role.RadioButton) { input = input.copy(mode = mode) },
                        verticalAlignment = Alignment.CenterVertically) {
                        RadioButton(selected, onClick = null)
                        Text(stringResource(mode.label), modifier = Modifier.padding(start = 10.dp))
                    }
                }
                if (input.mode == LifetimeMode.UNTIL) UntilPicker(input.until) { input = input.copy(until = it) }
                else IntervalEditor(input.length, input.mode.label) { input = input.copy(length = it) }
                if (input.mode == LifetimeMode.IDLE) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Checkbox(input.capped, onCheckedChange = { input = input.copy(capped = it) })
                        Text(stringResource(R.string.temp_cap))
                    }
                    if (input.capped) IntervalEditor(input.limit, R.string.temp_cap) { input = input.copy(limit = it) }
                }
                if (!valid) Text(stringResource(R.string.temp_invalid), color = LocalMeshColors.current.destructive)
                Text(stringResource(R.string.temp_notice), style = MaterialTheme.typography.bodySmall)
                if (current != null) TextButton(onClick = { choose(null) }) { Text(stringResource(R.string.temp_regular)) }
            }
        }, confirmButton = {
            TextButton(enabled = valid, onClick = {
                checked = System.currentTimeMillis()
                input.rule(checked)?.let(choose)
            }) { Text(stringResource(R.string.save)) }
        }, dismissButton = { TextButton(onClick = close) { Text(stringResource(R.string.cancel)) } })
}
