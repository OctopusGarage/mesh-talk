package org.octopusgarage.meshtalk

import android.os.Build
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
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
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
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import uniffi.mesh_talk_mobile.Person

@Composable
internal fun Welcome(
    ui: PhoneState,
    unlock: (String?, String?, String, String?) -> Unit,
    unlockOnDevice: (Long, String, String?, DevicePassword) -> Unit,
    scan: () -> Unit,
    selectForm: (AccountForm) -> Unit,
    retry: () -> Unit,
    archive: (ArchiveChoice) -> Unit,
    cancelShare: (() -> Unit)?,
) {
    val colors = LocalMeshColors.current
    var name by remember { mutableStateOf("") }
    var alias by remember(ui.suggestedLogin) { mutableStateOf(ui.suggestedLogin.orEmpty()) }
    var proof by remember { mutableStateOf("") }
    var password by remember { mutableStateOf("") }
    var confirm by remember { mutableStateOf("") }
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var prompting by remember { mutableStateOf(false) }
    var biometricFailed by remember(alias, ui.unlocking) { mutableStateOf(false) }
    val working = ui.unlocking || prompting
    val entry = ui.entry
    val creating = entry?.form == AccountForm.Create
    val named = entry?.form != AccountForm.Unlock
    if (entry != null && entry.back() != entry) {
        BackHandler(enabled = !working) { selectForm(entry.back().form) }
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
                    Text(stringResource(R.string.error_account_read))
                    OutlinedButton(onClick = retry) { Text(stringResource(R.string.try_again)) }
                } else LinearProgressIndicator(Modifier.fillMaxWidth())
                return@form
            }
            Text(
                when {
                    creating && entry.hasAccounts -> stringResource(R.string.add_detail)
                    creating -> stringResource(R.string.create_detail)
                    ui.rekeyed -> stringResource(R.string.rekey_done)
                    ui.restored -> stringResource(R.string.archive_restored)
                    ui.suggestedLogin != null -> stringResource(R.string.linked_sign_in)
                    named -> stringResource(R.string.sign_in_detail)
                    else -> stringResource(R.string.unlock_detail)
                },
                color = colors.muted_foreground, lineHeight = 22.sp,
            )
            if (cancelShare != null) {
                Text(stringResource(R.string.share_sign_in))
                TextButton(onClick = cancelShare) { Text(stringResource(R.string.cancel)) }
            }
            if (creating) {
                if (entry.hasAccounts) {
                    TextButton(onClick = { selectForm(entry.back().form) }, enabled = !working) {
                        Text(if (entry.back().form == AccountForm.Unlock) stringResource(R.string.back_unlock) else stringResource(R.string.back_sign_in))
                    }
                }
                OutlinedButton(onClick = scan, enabled = !working,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp), shape = RoundedCornerShape(14.dp)) {
                    Text(stringResource(R.string.use_existing))
                }
                HorizontalDivider()
                Text(stringResource(R.string.create_title), style = MaterialTheme.typography.titleMedium)
            }
            if (named) LoginName(alias, !working && !ui.secondFactor) {
                if (!creating && alias != it) password = ""
                alias = it
            }
            if (creating) OutlinedTextField(
                name, { name = it }, label = { Text(stringResource(R.string.display_name)) },
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !working,
            )
            OutlinedTextField(
                password, { password = it }, label = { Text(stringResource(R.string.password)) },
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !working,
            )
            if (ui.secondFactor) OutlinedTextField(
                proof, { proof = it }, label = { Text(stringResource(R.string.second_factor)) },
                visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !working,
            )
            if (creating) {
                OutlinedTextField(
                    confirm, { confirm = it }, label = { Text(stringResource(R.string.confirm_password)) },
                    visualTransformation = PasswordVisualTransformation(),
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                    modifier = Modifier.fillMaxWidth(), singleLine = true, enabled = !working,
                    isError = confirm.isNotEmpty() && confirm != password,
                )
                Text(stringResource(R.string.password_hint),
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
                enabled = !working && password.isNotBlank() &&
                    (!named || alias.isNotBlank()) && (!ui.secondFactor || proof.isNotBlank()) &&
                    (!creating || (name.isNotBlank() && password.length >= 8 && password == confirm)),
                modifier = Modifier.fillMaxWidth().heightIn(min = 54.dp),
                shape = RoundedCornerShape(14.dp),
            ) {
                if (working) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                else Text(if (creating) stringResource(R.string.create_action) else if (named) stringResource(R.string.sign_in) else stringResource(R.string.unlock), fontSize = 16.sp)
            }
            if (Build.VERSION.SDK_INT >= 30 && ui.deviceUnlock && entry.form == AccountForm.SignIn) {
                OutlinedButton(
                    onClick = {
                        val login = alias.trim()
                        val factor = proof.trim().takeIf { ui.secondFactor }
                        password = ""
                        proof = ""
                        biometricFailed = false
                        prompting = true
                        scope.launch {
                            try {
                                val credential = DeviceUnlock.read(context, login) ?: return@launch
                                unlockOnDevice(ui.lockGeneration, login, factor, credential)
                            } catch (error: Exception) {
                                if (error is CancellationException) throw error
                                biometricFailed = true
                            } finally {
                                prompting = false
                            }
                        }
                    },
                    enabled = !working && alias.isNotBlank() && (!ui.secondFactor || proof.isNotBlank()),
                    modifier = Modifier.fillMaxWidth().heightIn(min = 50.dp), shape = RoundedCornerShape(14.dp),
                ) { Text(stringResource(R.string.biometric_unlock)) }
                if (biometricFailed) Text(stringResource(R.string.biometric_unavailable),
                    color = MaterialTheme.colorScheme.error)
            }
            if (!creating) {
                if (ui.secondFactor) {
                    TextButton(onClick = { selectForm(AccountForm.SignIn) },
                        enabled = !working, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.another_login)) }
                }
                if (entry.legacy && entry.named) {
                    TextButton(
                        onClick = { selectForm(if (named) AccountForm.Unlock else AccountForm.SignIn) },
                        enabled = !working, modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(if (named) stringResource(R.string.unlock_legacy) else stringResource(R.string.use_login_name))
                    }
                }
                OutlinedButton(onClick = { selectForm(AccountForm.Create) },
                    enabled = !working, modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.add_account)) }
                TextButton(
                    onClick = { archive(if (named) ArchiveChoice.Export else ArchiveChoice.Legacy) },
                    enabled = !working, modifier = Modifier.fillMaxWidth(),
                ) { Text(stringResource(R.string.archive_export)) }
            }
            TextButton(onClick = { archive(ArchiveChoice.Restore) }, enabled = !working,
                modifier = Modifier.fillMaxWidth()) { Text(stringResource(R.string.archive_restore)) }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun Home(
    ui: PhoneState, phone: PhoneModel, theme: AppTheme,
    nearby: () -> Unit, chooseGroupPhoto: () -> Unit,
) {
    val me = ui.me ?: return
    val groups = phone.groups.view
    // One scheduled wake for the displayed directory or conversation.
    // Retire the old view even if the phone cannot currently reach a peer.
    val deadline = groups?.deadline
    if (deadline != null) {
        LaunchedEffect(deadline) {
            kotlinx.coroutines.delay((deadline - android.os.SystemClock.elapsedRealtime()).coerceAtLeast(0L))
            phone.groups.expire(deadline)
        }
        if (android.os.SystemClock.elapsedRealtime() >= deadline) return
    }
    if (groups?.id != null) {
        key(ui.lockGeneration, groups.id) {
            GroupChat(groups, phone.groups, phone.forwarding, phone.files, phone.clipboard, phone.timers,
                phone.reveals, phone.localHistory, phone.followUps, phone.calls.meetings, phone.translations,
                ui.network == NetworkState.Active, chooseGroupPhoto)
        }
        return
    }
    phone.transfers.position?.let { cursor ->
        key(cursor) { TransferScreen(phone.transfers, cursor, me.accountId) }
        return
    }
    var finding by remember(ui.lockGeneration, me.accountId) { mutableStateOf(false) }
    if (finding) {
        SearchChats(phone, me.accountId) { finding = false }
        return
    }
    var following by remember(ui.lockGeneration, me.accountId) { mutableStateOf(false) }
    if (following) {
        FollowUpScreen(phone, me.accountId) { following = false }
        return
    }
    phone.favorites.position?.let { position ->
        Favorites(ui.favoriteRevision, phone.favorites, phone.files, position, phone.favorites::close)
        return
    }
    val colors = LocalMeshColors.current
    val directory = ui.directory
    val showNearby = directory.nearby
    var menu by remember { mutableStateOf(false) }
    var choice by remember { mutableStateOf<PhoneChoice?>(null) }
    when (choice) {
        PhoneChoice.Nearby -> PhoneChoiceDialog(
            R.string.discovery_after_unlock, R.string.discovery_after_unlock_detail, R.string.discovery_read_error,
            R.string.discovery_reset, R.string.discovery_save_error.takeIf { it == ui.problem },
            ui.discoveryMode == DiscoveryMode.AfterUnlock, ui.discoveryMode == DiscoveryMode.Unreadable,
            ui.savingDiscovery, ui.network == NetworkState.Active, phone::discoverAfterUnlock,
        ) { choice = null }
        PhoneChoice.Return -> PhoneChoiceDialog(
            R.string.lock_delay, R.string.lock_delay_detail, R.string.lock_delay_read_error,
            R.string.lock_now_default, R.string.lock_delay_error.takeIf { it == ui.problem },
            ui.lockDelay == LockDelay.Short, ui.lockDelay == LockDelay.Unreadable, ui.savingLockDelay,
            true, phone::delayLock,
        ) { choice = null }
        null -> Unit
    }
    var managing by remember(ui.lockGeneration, me.accountId) { mutableStateOf(false) }
    if (managing) ManagedContactsDialog(phone.contactDirectory) { managing = false }
    var permissions by remember(ui.lockGeneration, me.accountId) { mutableStateOf(false) }
    if (permissions) PermissionDialog(phone.personalPermissions, ui.network == NetworkState.Active) { permissions = false }
    var storage by remember(ui.lockGeneration, me.accountId) { mutableStateOf(false) }
    if (storage) HistorySettings(phone.history) { storage = false }
    var showAlerts by remember { mutableStateOf(false) }
    if (ui.network == NetworkState.Active && showAlerts) {
        MessageAlertDialog(phone) { showAlerts = false }
    }
    LaunchedEffect(ui.network) { if (ui.network != NetworkState.Active) showAlerts = false }
    var language by remember { mutableStateOf(false) }
    if (language) {
        LanguageDialog(ui.appearance?.language, { language = false }) { tag ->
            language = false
            phone.chooseAppearance(uniffi.mesh_talk_mobile.AppearanceField.LANGUAGE, tag)
        }
    }
    val listState = key(showNearby, directory.first) { rememberLazyListState() }
    val people = ui.people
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
        IconButton(onClick = { finding = true }) { Icon(Icons.Default.Search, stringResource(R.string.search_chats)) }
        IconButton(onClick = phone::lock) { Icon(Icons.Default.Lock, stringResource(R.string.lock_profile)) }
        Box {
            IconButton(onClick = { menu = true }) { Icon(Icons.Default.MoreVert, stringResource(R.string.appearance_identity)) }
            DropdownMenu(expanded = menu, onDismissRequest = { menu = false }) {
                DropdownMenuItem(text = { Text(stringResource(R.string.switch_account)) }, onClick = {
                    menu = false
                    phone.lock()
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.drive_title)) }, onClick = {
                    menu = false
                    phone.drive.open()
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.transfers)) }, onClick = {
                    menu = false
                    phone.transfers.open()
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.follow_title)) }, onClick = {
                    menu = false
                    following = true
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.favorites)) }, onClick = {
                    menu = false
                    phone.favorites.open()
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.my_profile)) }, onClick = {
                    menu = false
                    phone.profile.open()
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.security_title)) }, onClick = {
                    menu = false
                    phone.security.open()
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.privacy_title)) }, onClick = {
                    menu = false
                    permissions = true
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.contact_management)) }, onClick = {
                    menu = false
                    managing = true
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.history_settings)) }, onClick = {
                    menu = false
                    storage = true
                })
                DropdownMenuItem(text = { Text(stringResource(R.string.lock_delay)) }, onClick = {
                    menu = false
                    choice = PhoneChoice.Return
                })
                if (ui.network == NetworkState.Active || ui.discoveryMode != DiscoveryMode.Manual) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.discovery_after_unlock)) },
                        onClick = { menu = false; choice = PhoneChoice.Nearby },
                    )
                }
                if (ui.network == NetworkState.Active) {
                    DropdownMenuItem(
                        text = { Text(stringResource(R.string.message_alerts)) },
                        onClick = { menu = false; showAlerts = true },
                        trailingIcon = { if (phone.alerts.mode == AlertMode.Enabled) Icon(Icons.Default.Check, null) },
                    )
                }
                DropdownMenuItem(text = { Text(stringResource(R.string.linked_devices)) }, onClick = {
                    menu = false
                    phone.linking.showDevices()
                })
                HorizontalDivider()
                Text(stringResource(R.string.appearance), modifier = Modifier.padding(16.dp), fontWeight = FontWeight.SemiBold)
                DropdownMenuItem(text = { Text(stringResource(R.string.language)) },
                    enabled = !ui.changingAppearance, onClick = {
                        language = true
                        menu = false
                    })
                AppTheme.entries.forEach { option ->
                    DropdownMenuItem(text = { Text(stringResource(when (option) {
                        AppTheme.System -> R.string.system
                        AppTheme.Light -> R.string.light
                        AppTheme.Dark -> R.string.dark
                        AppTheme.OLED -> R.string.oled
                    })) }, enabled = !ui.changingAppearance, onClick = {
                        phone.chooseAppearance(uniffi.mesh_talk_mobile.AppearanceField.THEME, option.value)
                        menu = false
                    }, trailingIcon = { if (option == theme) Icon(Icons.Default.Check, null) })
                }
                HorizontalDivider()
                Text(stringResource(R.string.account), Modifier.padding(start = 16.dp, top = 12.dp), fontWeight = FontWeight.SemiBold)
                Text(me.accountId.chunked(16).joinToString("\n"), Modifier.padding(16.dp), fontFamily = FontFamily.Monospace)
            }
        }
    }
    PrimaryTabRow(selectedTabIndex = if (groups != null) 1 else if (showNearby) 2 else 0, containerColor = colors.conversation_surface) {
        Tab(selected = groups == null && !showNearby, onClick = { phone.groups.reset(); phone.browse(false) }, text = { Text(stringResource(R.string.chats)) })
        Tab(selected = groups != null, onClick = { phone.groups.list() }, text = { Text(stringResource(R.string.groups)) })
        Tab(selected = groups == null && showNearby, onClick = { phone.groups.reset(); phone.browse(true) }, text = { Text(stringResource(R.string.nearby)) })
    }
    if (groups != null) {
        GroupDirectory(groups, phone.groups, phone.calls.meetings.invites.keys, ui.network == NetworkState.Active, nearby)
        return
    }
    if (showNearby || ui.network != NetworkState.Active && people.isNotEmpty()) {
        DiscoveryPanel(ui, phone, nearby)
    }
    if (ui.unreadFull) Text(stringResource(R.string.unread_full), color = colors.destructive,
        style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
    if (directory.loading) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        return
    }
    if (directory.previous != null || directory.next != null) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
            IconButton(onClick = { phone.browse(showNearby, directory.previous) }, enabled = directory.previous != null) {
                Icon(Icons.AutoMirrored.Filled.ArrowBack, stringResource(R.string.previous_page))
            }
            Text(stringResource(R.string.page_range, directory.start + 1, directory.start + people.size, directory.total),
                color = colors.muted_foreground, style = MaterialTheme.typography.bodySmall)
            IconButton(onClick = { phone.browse(showNearby, directory.next) }, enabled = directory.next != null) {
                Icon(Icons.AutoMirrored.Filled.ArrowForward, stringResource(R.string.next_page))
            }
        }
    }
    if (people.isEmpty()) {
        val waiting = ui.network == NetworkState.Active
        val title = if (!showNearby) stringResource(R.string.start_chat) else if (waiting) stringResource(R.string.looking_people) else stringResource(R.string.nearby_devices)
        val detail = if (!showNearby) stringResource(R.string.find_someone)
            else if (waiting) stringResource(R.string.open_other)
            else stringResource(R.string.offline_detail)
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
                Button(onClick = { phone.browse(true) }, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text(stringResource(R.string.find_people))
                }
            }
        }
    } else {
        LazyColumn(state = listState) {
            items(people, key = { it.accountId }) { person ->
                Row(Modifier.fillMaxWidth().clickable { phone.open(person) }.padding(18.dp, 13.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    val self = person.accountId == me.accountId
                    val title = if (self) stringResource(R.string.message_self) else person.name
                    Avatar(title, person.nearby, self)
                    Column(Modifier.padding(start = 14.dp).weight(1f)) {
                        val display = if (!showNearby && person.label?.pinned == true) {
                            stringResource(R.string.contact_pinned, title)
                        } else title
                        Text(display, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val preview = if (showNearby) null else person.draftPreview
                        if (preview == null) {
                            Text(person.accountId.take(10), fontFamily = FontFamily.Monospace, fontSize = 12.sp,
                                color = colors.muted_foreground)
                        } else {
                            Text(preview, maxLines = 1, overflow = TextOverflow.Ellipsis,
                                style = MaterialTheme.typography.bodySmall, color = colors.muted_foreground)
                        }
                    }
                    if (!showNearby && person.unread > 0u) {
                        Badge(containerColor = colors.primary, modifier = Modifier.padding(end = 6.dp)) {
                            Text(person.unread.toString())
                        }
                    }
                    Text(if (!showNearby && person.hasPendingSend) stringResource(R.string.send_unconfirmed)
                        else if (!showNearby && person.hasDraft) stringResource(R.string.draft) else if (self) stringResource(R.string.notes) else if (person.nearby) stringResource(R.string.nearby) else stringResource(R.string.device_offline),
                        style = MaterialTheme.typography.labelMedium,
                        color = if (person.nearby || person.hasDraft || person.hasPendingSend) colors.primary else colors.muted_foreground)
                }
                HorizontalDivider(Modifier.padding(start = 78.dp))
            }
        }
    }
}

@Composable
internal fun Avatar(displayName: String, nearby: Boolean, self: Boolean, description: String? = null) {
    val colors = LocalMeshColors.current
    val presence = description ?: stringResource(when {
        self -> R.string.private_notes
        nearby -> R.string.nearby
        else -> R.string.device_offline
    })
    Box(Modifier.size(46.dp).semantics { contentDescription = presence }) {
        Box(Modifier.fillMaxSize().clip(CircleShape).background(colors.bubble_own),
            contentAlignment = Alignment.Center) {
            val name = displayName.ifBlank { "?" }
            Text(name.substring(0, name.offsetByCodePoints(0, 1)).uppercase(),
                color = colors.bubble_own_foreground, fontWeight = FontWeight.Bold, fontSize = 20.sp)
        }
        if (nearby) Box(Modifier.align(Alignment.BottomEnd).size(13.dp).background(colors.card, CircleShape)
            .padding(2.dp).background(colors.presence_online, CircleShape))
    }
}

private enum class PhoneChoice { Nearby, Return }

@Composable
private fun PhoneChoiceDialog(
    title: Int, detail: Int, readError: Int, reset: Int, saveError: Int?,
    checked: Boolean, unreadable: Boolean, saving: Boolean, canEnable: Boolean,
    change: (Boolean) -> Unit, close: () -> Unit,
) {
    val label = stringResource(title)
    AlertDialog(
        onDismissRequest = close,
        title = { Text(label) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text(stringResource(detail))
                if (unreadable) {
                    Text(stringResource(readError), color = LocalMeshColors.current.destructive)
                    TextButton(enabled = !saving, onClick = { change(false) }) {
                        Text(stringResource(reset))
                    }
                } else {
                    Switch(checked = checked, onCheckedChange = change,
                        enabled = !saving && (checked || canEnable),
                        modifier = Modifier.semantics { contentDescription = label })
                }
                if (saving) LinearProgressIndicator()
                saveError?.let { Text(stringResource(it), color = LocalMeshColors.current.destructive) }
            }
        },
        confirmButton = { TextButton(onClick = close) { Text(stringResource(R.string.close)) } },
    )
}

@Composable
private fun DiscoveryPanel(ui: PhoneState, phone: PhoneModel, nearby: () -> Unit) {
    val colors = LocalMeshColors.current
    val active = ui.network == NetworkState.Active
    val starting = ui.network == NetworkState.Waiting || ui.network == NetworkState.Starting
    Surface(color = colors.card, shape = RoundedCornerShape(16.dp), modifier = Modifier.fillMaxWidth().padding(14.dp)) {
        Column(Modifier.padding(horizontal = 16.dp, vertical = 10.dp)) {
            Text(when (ui.network) {
                NetworkState.Off -> stringResource(R.string.allow_nearby)
                NetworkState.Waiting -> stringResource(R.string.connect_wifi)
                NetworkState.Starting -> stringResource(R.string.starting_discovery)
                NetworkState.Denied -> stringResource(R.string.allow_local)
                NetworkState.Failed -> stringResource(R.string.error_discovery)
                NetworkState.Active -> if (ui.me?.invisible == true) stringResource(R.string.discovery_hidden) else stringResource(R.string.discovery_visible)
            }, style = MaterialTheme.typography.bodyMedium, color = colors.muted_foreground)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (active) {
                    val visibility = stringResource(R.string.visible_nearby)
                    Switch(checked = ui.me?.invisible == false, onCheckedChange = { phone.visibility(!it) },
                        modifier = Modifier.semantics { contentDescription = visibility })
                    Spacer(Modifier.weight(1f))
                    IconButton(onClick = nearby) { Icon(Icons.Default.Refresh, stringResource(R.string.scan_again), tint = colors.primary) }
                }
                if (active || starting) {
                    TextButton(onClick = { phone.stopDiscovery() }) { Text(stringResource(R.string.disconnect)) }
                } else {
                    TextButton(onClick = nearby) { Text(if (ui.network == NetworkState.Off) stringResource(R.string.enable_discovery) else stringResource(R.string.try_again)) }
                }
            }
            if (active) ui.me?.let {
                RoutedDiscovery(it, phone)
                PostOffices(it, phone)
            }
        }
    }
}
