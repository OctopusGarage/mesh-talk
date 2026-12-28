package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

internal enum class TextLifetime(val durationMs: ULong?, val label: Int) {
    Keep(null, R.string.timer_keep),
    Minute(60_000uL, R.string.timer_minute),
    FiveMinutes(300_000uL, R.string.timer_five_minutes),
    Hour(3_600_000uL, R.string.timer_hour),
    Day(86_400_000uL, R.string.timer_day),
}

// Null input reads the current choice. Null output means the current owner
// could not confirm it. Keep must always be an explicit, successful result.
internal fun interface TextTimers {
    suspend fun apply(target: String, replacement: TextLifetime?): TextLifetime?
}

internal class TextTimerStore(private val access: MessageAccess) : TextTimers {
    override suspend fun apply(target: String, replacement: TextLifetime?) = access(false) { owner ->
        if (replacement != null) owner.setTextExpiry(target, replacement.durationMs)
        val saved = owner.textExpiry(target)
        TextLifetime.entries.single { it.durationMs == saved }
    }
}

internal data class TimerTarget(val id: String, val store: TextTimers)

internal class TextTimerState(private val target: TimerTarget) {
    var choice by mutableStateOf<TextLifetime?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    val ready get() = !busy && choice != null

    suspend fun change(next: TextLifetime? = null) {
        if (busy || (next != null && next == choice)) return
        busy = true
        try {
            choice = target.store.apply(target.id, next)
        } finally {
            busy = false
        }
    }
}

@Composable
internal fun rememberTextTimer(target: TimerTarget?): TextTimerState? {
    if (target == null) return null
    val state = remember(target) { TextTimerState(target) }
    LaunchedEffect(state) { state.change() }
    return state
}

// Only a visible, unconfirmed request needs its own wake-up. The message
// window already owns expiry for accepted rows.
@Composable
internal fun deadlinePassed(request: String?, at: ULong?): Boolean {
    if (at == null) return false
    var expired by remember(request, at) { mutableStateOf(at <= System.currentTimeMillis().toULong()) }
    LaunchedEffect(request, at) {
        delay((at.toLong() - System.currentTimeMillis()).coerceAtLeast(0))
        expired = true
    }
    return expired
}

@Composable
internal fun TextTimerControl(state: TextTimerState, enabled: Boolean) {
    val scope = rememberCoroutineScope()
    var choosing by remember(state) { mutableStateOf(false) }
    val current = state.choice
    val colors = LocalMeshColors.current
    if (state.busy) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        return
    }
    if (current == null) {
        TextButton(onClick = { scope.launch { state.change() } }) {
            Text(stringResource(R.string.timer_retry), color = colors.destructive)
        }
        return
    }
    TextButton(onClick = { choosing = true }, enabled = enabled) {
        Text(stringResource(R.string.timer_status, stringResource(current.label)))
    }
    if (choosing) AlertDialog(
        onDismissRequest = { choosing = false },
        title = { Text(stringResource(R.string.timer_title)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()).selectableGroup()) {
                Text(stringResource(R.string.timer_scope), style = MaterialTheme.typography.bodyMedium)
                Spacer(Modifier.height(8.dp))
                TextLifetime.entries.forEach { option ->
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(
                            selected = current == option, enabled = enabled, role = Role.RadioButton,
                            onClick = {
                                choosing = false
                                scope.launch { state.change(option) }
                            },
                        ),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = current == option, onClick = null)
                        Spacer(Modifier.width(12.dp))
                        Text(stringResource(option.label), Modifier.weight(1f))
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { choosing = false }) { Text(stringResource(R.string.close)) } },
    )
}
