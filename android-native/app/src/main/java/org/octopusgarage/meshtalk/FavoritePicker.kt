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

// Retain only the selection. The conversation owns body visibility and expiry.
@Composable
internal fun MessagePicker(
    initial: String, rows: List<Message>, close: () -> Unit,
    title: Int = R.string.favorite_many, confirm: Int = R.string.favorite_selected, save: (Set<String>) -> Unit,
) {
    val options = rows.filterNot { it.unavailable }
    var selected by remember(initial) { mutableStateOf(setOf(initial)) }
    val allowed = canSaveSelection(selected, options.map { it.id }.toSet())
    val list = rememberLazyListState()
    LaunchedEffect(initial) {
        val index = options.indexOfFirst { it.id == initial }
        if (index > 0) list.scrollToItem(index - 1)
    }
    AlertDialog(
        onDismissRequest = close,
        title = { Text(stringResource(title)) },
        text = {
            Column {
                if (!allowed && selected.isNotEmpty()) {
                    Text(stringResource(R.string.favorite_selection_changed), color = MaterialTheme.colorScheme.error)
                }
                LazyColumn(Modifier.fillMaxWidth().heightIn(max = 360.dp), state = list) {
                    items(options, key = { it.id }) { row ->
                        val checked = row.id in selected
                        Row(
                            Modifier.fillMaxWidth().heightIn(min = 48.dp)
                                .toggleable(checked, role = Role.Checkbox) {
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
            TextButton(enabled = allowed, onClick = { save(selected) }) {
                Text(stringResource(confirm, selected.size))
            }
        },
        dismissButton = { TextButton(onClick = close) { Text(stringResource(R.string.close)) } },
    )
}
