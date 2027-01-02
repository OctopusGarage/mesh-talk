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
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.Protection

@Composable
internal fun ComposerOptions(
    composer: Composer,
    timer: TextTimerState?,
    enabled: Boolean,
    edit: (Composer) -> Unit,
    translate: (() -> TranslationSource?)? = null,
) {
    var choosing by remember { mutableStateOf(false) }
    val protection = composer.protection
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        if (timer != null) Box(Modifier.weight(1f)) {
            if (composer.requestId == null || !timer.ready) TextTimerControl(timer, enabled)
            else Text(stringResource(if (composer.expiresAtMs != null) R.string.timer_frozen else R.string.timer_kept),
                color = LocalMeshColors.current.muted_foreground, style = MaterialTheme.typography.bodySmall)
        }
        if (translate != null && composer.translatable() &&
            (timer == null || timer.ready && timer.choice == TextLifetime.Keep)) {
            var request by remember(composer) { mutableStateOf<TranslationSource?>(null) }
            TextButton(onClick = { request = translate() }, enabled = enabled,
                modifier = if (timer != null) Modifier.weight(1f) else Modifier) {
                Text(stringResource(R.string.translate))
            }
            request?.let { TranslationDialog(it, { request = null }) }
        }
        TextButton(onClick = { choosing = true }, enabled = enabled,
            modifier = if (timer != null) Modifier.weight(1f) else Modifier) {
            Text(stringResource(protection?.action() ?: R.string.protection_title))
        }
    }
    if (choosing) ComposerChoices(
        R.string.protection_title, R.string.protection_detail, enabled,
        listOf(null, Protection.CLICK, Protection.AUTHENTICATE), protection,
        label = { it?.action() ?: R.string.protection_normal },
        dismiss = { choosing = false }, select = { edit(composer.protect(it)) },
    )
}

@Composable
internal fun <T> ComposerChoices(
    title: Int, detail: Int, enabled: Boolean, options: List<T>, current: T,
    label: (T) -> Int, dismiss: () -> Unit, select: (T) -> Unit,
) {
    SingleChoiceDialog(
        stringResource(title), stringResource(detail), enabled, options, current,
        label = { stringResource(label(it)) }, dismiss = dismiss, select = select,
    )
}

@Composable
internal fun <T> SingleChoiceDialog(
    title: String, detail: String, enabled: Boolean, options: List<T>, current: T,
    label: @Composable (T) -> String, dismiss: () -> Unit, select: (T) -> Unit,
) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()).selectableGroup()) {
                Text(detail, style = MaterialTheme.typography.bodyMedium)
                Spacer(Modifier.height(8.dp))
                options.forEach { option ->
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp).selectable(
                            selected = current == option, enabled = enabled, role = Role.RadioButton,
                            onClick = { dismiss(); select(option) },
                        ),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = current == option, onClick = null)
                        Spacer(Modifier.width(12.dp))
                        Text(label(option), Modifier.weight(1f))
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.close)) } },
    )
}
