package org.octopusgarage.meshtalk

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import uniffi.mesh_talk_mobile.Person

@Composable
internal fun Welcome(
    ui: PhoneState,
    unlock: (String?, String?, String, String?) -> Unit,
    scan: () -> Unit,
    selectForm: (AccountForm) -> Unit,
    retry: () -> Unit,
) {
    val colors = LocalMeshColors.current
    var name by remember { mutableStateOf("") }
    var alias by remember(ui.suggestedLogin) { mutableStateOf(ui.suggestedLogin.orEmpty()) }
    var proof by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirm by remember { mutableStateOf("") }
    val entry = ui.entry
    val creating = entry?.form == AccountForm.Create
    val named = entry?.form != AccountForm.Unlock
    if (entry != null && entry.back() != entry) {
        BackHandler(enabled = !ui.unlocking) { selectForm(entry.back().form) }
    }
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(28.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Column(Modifier.widthIn(max = 420.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) form@{
            Image(painterResource(R.mipmap.ic_launcher), null, Modifier.size(72.dp))
            Text("Mesh-Talk", fontWeight = FontWeight.Bold, fontSize = 32.sp, letterSpacing = (-1).sp)
            if (entry == null) {
                if (ui.entryUnavailable) {
                    Text("Couldn’t read the accounts on this phone.")
                    OutlinedButton(onClick = retry) { Text("Try again") }
                } else LinearProgressIndicator(Modifier.fillMaxWidth())
                return@form
            }
            Text(
                when {
                    creating && entry.hasAccounts -> "Add an account. Your other accounts and chats stay on this phone."
                    creating -> "Create an account or link this phone to a device you already use."
                    ui.suggestedLogin != null -> "Device linked. Sign in with your existing account."
                    named -> "Sign in to read your chats on this phone."
                    else -> "Unlock your local profile to read your chats."
                },
                color = colors.muted_foreground, lineHeight = 22.sp,
            )
            if (creating) {
                if (entry.hasAccounts) {
                    TextButton(onClick = { selectForm(entry.back().form) }, enabled = !ui.unlocking) {
                        Text(if (entry.back().form == AccountForm.Unlock) "Back to unlock" else "Back to sign in")
                    }
                }
                OutlinedButton(onClick = scan, enabled = !ui.unlocking,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp), shape = RoundedCornerShape(14.dp)) {
                    Text("Use an account from another device")
                }
                HorizontalDivider()
                Text("Create an account", style = MaterialTheme.typography.titleMedium)
            }
            if (named) LoginName(alias, !ui.unlocking && !ui.secondFactor) {
                if (!creating && alias != it) password = ""
                alias = it
            }
            if (creating) OutlinedTextField(
                name, { name = it }, label = { Text("Display name") },
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !ui.unlocking,
            )
            OutlinedTextField(
                password, { password = it }, label = { Text("Password") },
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !ui.unlocking,
            )
            if (ui.secondFactor) OutlinedTextField(
                proof, { proof = it }, label = { Text("Authenticator or recovery code") },
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !ui.unlocking,
            )
            if (creating) {
                OutlinedTextField(
                    confirm, { confirm = it }, label = { Text("Confirm password") },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !ui.unlocking,
                    isError = confirm.isNotEmpty() && confirm != password,
                )
                Text("Use at least 8 characters. Keep your password safe. We can’t reset it.",
                    style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
            }
            Button(
                onClick = {
                    unlock(if (creating) name.trim() else null, alias.trim().takeIf { named }, password,
                        proof.trim().takeIf { ui.secondFactor })
                    if (entry.form != AccountForm.SignIn || ui.secondFactor) password = ""
                    proof = ""
                    confirm = ""
                },
                enabled = !ui.unlocking && password.isNotBlank() &&
                    (!named || alias.isNotBlank()) && (!ui.secondFactor || proof.isNotBlank()) &&
                    (!creating || (name.isNotBlank() && password.length >= 8 && password == confirm)),
                modifier = Modifier.fillMaxWidth().heightIn(min = 54.dp),
                shape = RoundedCornerShape(14.dp),
            ) {
                if (ui.unlocking) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                else Text(if (creating) "Create account" else if (named) "Sign in" else "Unlock", fontSize = 16.sp)
            }
            if (!creating) {
                if (ui.secondFactor) {
                    TextButton(onClick = { selectForm(AccountForm.SignIn) },
                        enabled = !ui.unlocking, modifier = Modifier.fillMaxWidth()) { Text("Use another login") }
                }
                if (entry.legacy && entry.named) {
                    TextButton(
                        onClick = { selectForm(if (named) AccountForm.Unlock else AccountForm.SignIn) },
                        enabled = !ui.unlocking, modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (named) "Unlock original profile with password" else "Sign in with a login name")
                    }
                }
                OutlinedButton(onClick = { selectForm(AccountForm.Create) },
                    enabled = !ui.unlocking, modifier = Modifier.fillMaxWidth()) { Text("Add account") }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun Home(
    ui: PhoneState, phone: PhoneModel, theme: AppTheme,
    chooseTheme: (AppTheme) -> Unit, nearby: () -> Unit,
) {
    val me = ui.me ?: return
    val colors = LocalMeshColors.current
    var showNearby by rememberSaveable { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    val listState = rememberLazyListState()
    val people = ui.people.filter { if (showNearby) it.nearby else it.hasHistory || it.hasDraft || it.accountId == me.accountId }
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp, top = 14.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Image(painterResource(R.mipmap.ic_launcher), null, Modifier.size(42.dp))
        Column(Modifier.padding(horizontal = 12.dp).weight(1f)) {
            Text("Mesh-Talk", fontSize = 23.sp, fontWeight = FontWeight.Bold, letterSpacing = (-0.5).sp)
            Text(me.displayName, color = colors.muted_foreground, maxLines = 1, overflow = TextOverflow.Ellipsis,
                style = MaterialTheme.typography.bodyMedium)
        }
        IconButton(onClick = phone::lock) { Icon(Icons.Default.Lock, "Lock profile") }
        Box {
            IconButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, "Appearance and identity") }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(text = { Text("Switch account") }, onClick = {
                    menu = false
                    phone.lock()
                })
                DropdownMenuItem(text = { Text("Linked devices") }, onClick = {
                    menu = false
                    phone.linking.showDevices()
                })
                HorizontalDivider()
                Text("Appearance", modifier = Modifier.padding(16.dp), fontWeight = FontWeight.SemiBold)
                AppTheme.entries.forEach { option ->
                    DropdownMenuItem(text = { Text(option.name) }, onClick = {
                        chooseTheme(option)
                        menu = false
                    }, trailingIcon = { if (option == theme) Icon(Icons.Default.Check, null) })
                }
                HorizontalDivider()
                Text("Account", Modifier.padding(start = 16.dp, top = 12.dp), fontWeight = FontWeight.SemiBold)
                Text(me.accountId.chunked(16).joinToString("\n"), Modifier.padding(16.dp), fontFamily = FontFamily.Monospace)
            }
        }
    }
    PrimaryTabRow(selectedTabIndex = if (showNearby) 1 else 0, containerColor = colors.conversation_surface) {
        Tab(selected = !showNearby, onClick = { showNearby = false }, text = { Text("Chats") })
        Tab(selected = showNearby, onClick = { showNearby = true }, text = { Text("Nearby") })
    }
    if (showNearby || ui.network != NetworkState.Active && people.isNotEmpty()) {
        DiscoveryPanel(ui, phone, nearby)
    }
    if (people.isEmpty()) {
        val waiting = ui.network == NetworkState.Active
        val title = if (!showNearby) "Start a conversation" else if (waiting) "Looking for people" else "Nearby devices"
        val detail = if (!showNearby) "Find someone on your Wi-Fi to send your first encrypted message."
            else if (waiting) "Open Mesh-Talk on another device connected to the same Wi-Fi."
            else "Your saved chats are available even when discovery is off."
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(28.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center,
        ) {
            Box(Modifier.size(116.dp), contentAlignment = Alignment.Center) {
                Canvas(Modifier.fillMaxSize()) {
                    for (i in 1..3) drawCircle(colors.primary.copy(alpha = 0.38f / i),
                        radius = size.minDimension * i / 6.2f, style = Stroke(1.dp.toPx()))
                }
                Icon(if (showNearby) Icons.Default.Person else Icons.Default.Email, null,
                    tint = colors.primary, modifier = Modifier.size(29.dp))
            }
            Spacer(Modifier.height(20.dp))
            Text(title, fontWeight = FontWeight.SemiBold, fontSize = 21.sp, textAlign = TextAlign.Center)
            Spacer(Modifier.height(10.dp))
            Text(detail, color = colors.muted_foreground, textAlign = TextAlign.Center,
                modifier = Modifier.widthIn(max = 300.dp), lineHeight = 22.sp)
            if (!showNearby) {
                Spacer(Modifier.height(22.dp))
                Button(onClick = { showNearby = true }, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Find people")
                }
            }
        }
    } else {
        LazyColumn(state = listState) {
            items(people, key = { it.accountId }) { person ->
                Row(Modifier.fillMaxWidth().clickable { phone.open(person) }.padding(18.dp, 13.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Avatar(person)
                    Column(Modifier.padding(start = 14.dp).weight(1f)) {
                        Text(person.name, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        Text(person.accountId.take(10), fontFamily = FontFamily.Monospace, fontSize = 12.sp, color = colors.muted_foreground)
                    }
                    Text(if (person.hasDraft) "Draft" else if (person.accountId == me.accountId) "Notes" else if (person.nearby) "Nearby" else "Offline",
                        style = MaterialTheme.typography.labelMedium,
                        color = if (person.nearby || person.hasDraft) colors.primary else colors.muted_foreground)
                }
                HorizontalDivider(Modifier.padding(start = 78.dp))
            }
        }
    }
}

@Composable
internal fun Avatar(person: Person) {
    val colors = LocalMeshColors.current
    Box(Modifier.size(46.dp).semantics { contentDescription = if (person.nearby) "Nearby" else "Offline" }) {
        Box(Modifier.fillMaxSize().clip(CircleShape).background(colors.bubble_own),
            contentAlignment = Alignment.Center) {
            val name = person.name.ifBlank { "?" }
            Text(name.substring(0, name.offsetByCodePoints(0, 1)).uppercase(),
                color = colors.bubble_own_foreground, fontWeight = FontWeight.Bold, fontSize = 20.sp)
        }
        if (person.nearby) Box(Modifier.align(Alignment.BottomEnd).size(13.dp).background(colors.card, CircleShape)
            .padding(2.dp).background(colors.presence_online, CircleShape))
    }
}

@Composable
private fun DiscoveryPanel(ui: PhoneState, phone: PhoneModel, nearby: () -> Unit) {
    val colors = LocalMeshColors.current
    val active = ui.network == NetworkState.Active
    val starting = ui.network == NetworkState.Waiting || ui.network == NetworkState.Starting
    Surface(color = colors.card, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth().padding(14.dp)) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) {
            Text(when (ui.network) {
                NetworkState.Off -> "Allow nearby devices to see your name and connect over Wi-Fi while this app is open."
                NetworkState.Waiting -> "Connect to Wi-Fi to find people nearby."
                NetworkState.Starting -> "Starting discovery…"
                NetworkState.Denied -> "Allow local network access to start discovery."
                NetworkState.Failed -> "Couldn’t start discovery. Check Wi-Fi and try again."
                NetworkState.Active -> if (ui.me?.invisible == true) "Hidden from public discovery" else "Visible on this Wi-Fi"
            }, style = MaterialTheme.typography.bodyMedium, color = colors.muted_foreground)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (active) {
                    Switch(checked = ui.me?.invisible == false, onCheckedChange = { phone.visibility(!it) },
                        modifier = Modifier.semantics { contentDescription = "Visible to nearby people" })
                    Spacer(Modifier.weight(1f))
                    IconButton(onClick = nearby) { Icon(Icons.Default.Refresh, "Scan again", tint = colors.primary) }
                }
                if (active || starting) {
                    TextButton(onClick = { phone.stopDiscovery() }) { Text("Disconnect") }
                } else {
                    TextButton(onClick = nearby) { Text(if (ui.network == NetworkState.Off) "Enable discovery" else "Try again") }
                }
            }
        }
    }
}
