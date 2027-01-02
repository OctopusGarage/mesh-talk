package org.octopusgarage.meshtalk

import android.content.ClipboardManager
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import java.util.Locale
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch

@Composable
internal fun TranslationDialog(
    input: TranslationSource, close: () -> Unit,
    service: TranslationService? = null,
) {
    val context = LocalContext.current
    val translator = service ?: remember(context) { PhoneTranslationService(context) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val locale = LocalConfiguration.current.locales[0]
    val scope = rememberCoroutineScope()
    val finish by rememberUpdatedState(close)
    fun onClose() {
        scope.cancel()
        finish()
    }
    var method by remember(input) { mutableStateOf(TranslationMethod.Device) }
    var languages by remember(input, method) { mutableStateOf<List<LanguagePair>?>(null) }
    var pair by remember(input, method) { mutableStateOf<LanguagePair?>(null) }
    var busy by remember(input) { mutableStateOf(false) }
    var problem by remember(input, method, pair) { mutableStateOf<Int?>(null) }
    var result by remember(input, method, pair) { mutableStateOf<String?>(null) }
    if (!input.current()) {
        LaunchedEffect(input) { onClose() }
        return
    }

    DisposableEffect(lifecycle, input) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) onClose()
        }
        lifecycle.addObserver(observer)
        onDispose { lifecycle.removeObserver(observer) }
    }
    LaunchedEffect(input, method, translator) {
        val choices = try {
            translator.languages(method)
        } catch (cancel: CancellationException) {
            throw cancel
        } catch (_: Exception) {
            emptyList()
        }
        languages = choices
        pair = defaultPair(choices, locale)
    }
    fun action(block: suspend () -> Unit) {
        if (busy) return
        busy = true
        problem = null
        scope.launch {
            try {
                if (lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED)) block() else onClose()
            } catch (cancel: CancellationException) {
                throw cancel
            } catch (_: Exception) {
                problem = R.string.translate_error
            } finally {
                busy = false
            }
        }
    }
    AlertDialog(
        onDismissRequest = ::onClose,
        title = { Text(stringResource(if (input.replace == null) R.string.translate else R.string.translate_draft)) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(input.text, Modifier.heightIn(max = 144.dp).verticalScroll(rememberScrollState()))
                HorizontalDivider()
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    for (provider in TranslationMethod.entries) {
                        FilterChip(selected = method == provider, enabled = !busy, onClick = { method = provider },
                            label = { Text(stringResource(if (provider == TranslationMethod.Device)
                                R.string.translate_device else R.string.translate_google)) })
                    }
                }
                if (method == TranslationMethod.Google) Text(
                    stringResource(R.string.translate_disclosure), style = MaterialTheme.typography.bodySmall,
                )
                val choices = languages
                val selected = pair
                if (choices == null || busy) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (choices?.isEmpty() == true) Text(stringResource(
                    if (method == TranslationMethod.Device) R.string.translate_unavailable else R.string.translate_error))
                if (choices != null && selected != null) {
                    if (method == TranslationMethod.Device) {
                        LanguageChoice(R.string.translate_from, choices.map { it.source }, selected.source, locale, !busy) { code ->
                            val offered = choices.filter { it.source == code }
                            pair = offered.firstOrNull { it.target == selected.target } ?: defaultPair(offered, locale)
                        }
                    }
                    LanguageChoice(R.string.translate_to, choices.filter { it.source == selected.source }.map { it.target },
                        selected.target, locale, !busy) { pair = selected.copy(target = it) }
                }
                problem?.let { Text(stringResource(it), color = MaterialTheme.colorScheme.error) }
                result?.let { translated ->
                    HorizontalDivider()
                    Text(translated)
                    TextButton(enabled = !busy, onClick = {
                        action {
                            if (!input.confirm()) return@action onClose()
                            val manager = context.getSystemService(ClipboardManager::class.java)
                            checkNotNull(manager).setPrimaryClip(privateClip(context.getString(R.string.app_name), translated))
                            onClose()
                        }
                    }) { Text(stringResource(R.string.copy_messages)) }
                }
            }
        },
        dismissButton = { TextButton(onClick = ::onClose) { Text(stringResource(R.string.close)) } },
        confirmButton = {
            val translated = result
            val applyText = input.replace
            if (translated == null) {
                TextButton(enabled = !busy && pair != null, onClick = {
                    val selected = pair ?: return@TextButton
                    action {
                        result = translator.translate(input, method, selected)
                        if (result == null) problem = R.string.translate_error
                    }
                }) { Text(stringResource(if (method == TranslationMethod.Google)
                    R.string.translate_confirm else R.string.translate)) }
            } else if (applyText != null) {
                TextButton(enabled = !busy && translated.toByteArray().size <= Composer.MAX_BYTES, onClick = {
                    action {
                        if (input.confirm()) applyText(translated)
                        onClose()
                    }
                }) { Text(stringResource(R.string.translate_replace)) }
            }
        },
    )
}

@Composable
private fun LanguageChoice(
    label: Int, choices: List<String>, current: String, locale: Locale, enabled: Boolean, choose: (String) -> Unit,
) {
    fun language(code: String) = Locale.forLanguageTag(code).getDisplayName(locale).ifBlank { code }
    var expanded by remember { mutableStateOf(false) }
    OutlinedButton(onClick = { expanded = true }, enabled = enabled, modifier = Modifier.fillMaxWidth()) {
        Text(stringResource(label, language(current)))
    }
    if (expanded) SingleChoiceDialog(
        stringResource(R.string.language), stringResource(label, language(current)), enabled,
        choices.distinct().sortedBy(::language), current, { language(it) }, { expanded = false }, choose,
    )
}
