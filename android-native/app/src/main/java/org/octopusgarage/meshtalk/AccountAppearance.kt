package org.octopusgarage.meshtalk

import android.content.res.Configuration
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalResources
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import java.util.Locale

internal enum class AppTheme(val value: String?) {
    System(null), Light("light"), Dark("dark"), OLED("oled");

    companion object {
        fun from(value: String?) = entries.firstOrNull { it.value == value } ?: System
    }
}

private val languages = linkedMapOf(
    "en" to "English", "es" to "Español", "pt-BR" to "Português (Brasil)",
    "ja" to "日本語", "ko" to "한국어", "zh-Hans" to "简体中文",
    "zh-Hant" to "繁體中文", "yue" to "粵語",
)

// Scope the override to one unlocked session. Changing the OS app locale
// here would also relocalize sign-in and every other user on this device.
@Composable
internal fun AccountLanguage(language: String?, content: @Composable () -> Unit) {
    val context = LocalContext.current
    val config = LocalConfiguration.current
    val localized = remember(context, config, language) {
        if (language == null || language !in languages) context.resources
        else context.createConfigurationContext(Configuration(config).apply {
            setLocale(Locale.forLanguageTag(language))
        }).resources
    }
    CompositionLocalProvider(
        LocalResources provides localized,
        LocalConfiguration provides localized.configuration,
        LocalLayoutDirection provides if (language != null && language in languages) LayoutDirection.Ltr else LocalLayoutDirection.current,
        content = content,
    )
}

@Composable
internal fun LanguageDialog(current: String?, dismiss: () -> Unit, choose: (String?) -> Unit) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(stringResource(R.string.language)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()).selectableGroup()) {
                val choices = listOf(null to stringResource(R.string.system)) + languages.toList()
                choices.forEach { (key, label) ->
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 48.dp)
                            .selectable(selected = current == key, role = Role.RadioButton, onClick = { choose(key) }),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        RadioButton(selected = current == key, onClick = null)
                        Text(label)
                    }
                }
                Text(stringResource(R.string.language_privacy), style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = { TextButton(onClick = dismiss) { Text(stringResource(R.string.cancel)) } },
    )
}
