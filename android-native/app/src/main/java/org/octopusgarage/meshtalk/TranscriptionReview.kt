package org.octopusgarage.meshtalk

import android.content.ClipboardManager
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource

@Composable
internal fun TranscriptionReview(
    transcript: TakeTranscript, clip: VoiceClip, caption: String,
    current: () -> Boolean, accept: (String) -> Unit,
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val idle = current()
    var language by remember(clip) { mutableStateOf("auto") }
    DisposableEffect(clip) {
        onDispose { transcript.clear() }
    }
    if (transcript.busy) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        Text(stringResource(R.string.speech_running))
        TextButton(onClick = transcript::clear) { Text(stringResource(R.string.cancel)) }
        return
    }
    LanguageChoice(R.string.speech_language, speechLanguages, language, LocalConfiguration.current.locales[0], idle) {
        if (language != it) {
            transcript.clear()
            language = it
        }
    }
    OutlinedButton(enabled = idle, onClick = { transcript.start(scope, clip, language, current) }) {
        Text(stringResource(R.string.speech_transcribe))
    }
    if (transcript.failed) {
        Text(stringResource(R.string.speech_failed), color = MaterialTheme.colorScheme.error)
    }
    transcript.text?.let { proposal ->
        Text(stringResource(R.string.speech_review), style = MaterialTheme.typography.bodySmall)
        Text(proposal)
        OutlinedButton(enabled = idle, onClick = {
            if (current() && transcript.text == proposal) {
                accept(proposal)
                transcript.clear()
            }
        }) {
            Text(stringResource(if (caption.isEmpty()) R.string.speech_caption else R.string.speech_replace))
        }
        TextButton(enabled = idle, onClick = {
            if (current() && transcript.text == proposal) {
                val clipboard = context.getSystemService(ClipboardManager::class.java)
                clipboard?.setPrimaryClip(privateClip(context.getString(R.string.app_name), proposal))
            }
        }) { Text(stringResource(R.string.copy_messages)) }
    }
}
