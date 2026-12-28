package org.octopusgarage.meshtalk

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import uniffi.mesh_talk_mobile.Message

internal fun pickerStart(ids: List<String>, initial: String) = (ids.indexOf(initial) - 1).coerceAtLeast(0)

// Retain only the selection. The conversation owns body visibility and expiry.
@Composable
internal fun MessagePicker(
    initial: String, rows: List<Message>, close: () -> Unit,
    title: Int = R.string.favorite_many, confirm: Int = R.string.favorite_selected,
    detail: Int? = null, busy: Boolean = false, save: (Set<String>) -> Unit,
) {
    val options = rows.filterNot { it.unavailable }
    var selected by remember(initial) { mutableStateOf(setOf(initial)) }
    val ids = options.map { it.id }
    val allowed = canSaveSelection(selected, ids.toSet())
    // Position the first dialog layout, before the IME and window insets
    // can change the height of a partially visible list.
    val list = key(initial) {
        rememberLazyListState(initialFirstVisibleItemIndex = pickerStart(ids, initial))
    }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(title)) },
        text = {
            Column {
                detail?.let {
                    Text(stringResource(it), style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.padding(bottom = 8.dp))
                }
                if (!allowed && selected.isNotEmpty()) {
                    Text(stringResource(R.string.favorite_selection_changed), color = MaterialTheme.colorScheme.error)
                }
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 360.dp), state = list) {
                    items(options, key = { it.id }) { row ->
                        val checked = row.id in selected
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp)
                                .toggleable(checked, enabled = !busy, role = Role.Checkbox) {
                                    selected = if (it) selected + row.id else selected - row.id
                                }.padding(vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Checkbox(checked, onCheckedChange = null)
                            Text(row.text, Modifier.weight(1f).padding(start = 10.dp),
                                maxLines = 3, overflow = TextOverflow.Ellipsis)
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = allowed && !busy, onClick = { save(selected) }) {
                Text(stringResource(confirm, selected.size))
            }
        },
        dismissButton = { TextButton(onClick = close) { Text(stringResource(R.string.close)) } },
    )
}
