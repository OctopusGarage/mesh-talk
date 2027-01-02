package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import java.util.Locale

@Composable
internal fun LanguageChoice(
    label: Int, choices: List<String>, current: String, locale: Locale, enabled: Boolean, choose: (String) -> Unit,
) {
    val automatic = stringResource(R.string.speech_detect)
    fun language(code: String) = if (code == "auto") automatic
        else Locale.forLanguageTag(code).getDisplayName(locale).ifBlank { code }
    var expanded by remember { mutableStateOf(false) }
    OutlinedButton(onClick = { expanded = true }, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
        Text(stringResource(label, language(current)))
    }
    if (expanded) SingleChoiceDialog(
        stringResource(R.string.language), stringResource(label, language(current)), enabled,
        choices.distinct().sortedBy(::language), current, { language(it) }, { expanded = false }, choose,
    )
}
