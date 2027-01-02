package org.octopusgarage.meshtalk

import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.viewModels
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.compose.collectAsStateWithLifecycle

private const val LAN = "android.permission.ACCESS_LOCAL_NETWORK"

class MainActivity : ComponentActivity() {
    internal val prompt = PermissionTransition()
    private val phone by viewModels<PhoneModel>()
    private val client get() = application as MeshTalkApplication
    private val saveArchive = registerForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) {
        phone.archives.receive(it, restoring = false)
    }
    private val openArchive = registerForActivityResult(ActivityResultContracts.OpenDocument()) {
        phone.archives.receive(it, restoring = true)
    }

    private fun chooseArchive(choice: ArchiveChoice) {
        phone.archives.pick(choice) {
            if (choice == ArchiveChoice.Restore) openArchive.launch(arrayOf("*/*"))
            else saveArchive.launch("Mesh-Talk.mtbackup")
        }
    }
    private val chooseFile = registerForActivityResult(ActivityResultContracts.OpenDocument()) {
        phone.files.receive(it)
    }
    private val packFile = registerForActivityResult(ActivityResultContracts.OpenDocument()) {
        phone.files.receive(it, packPicker = true)
    }
    private val saveFile = registerForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) {
        phone.files.receive(it)
    }
    private val recoveryFile = registerForActivityResult(ActivityResultContracts.CreateDocument("text/plain")) {
        phone.security.receive(it)
    }
    private val picker = registerForActivityResult(ActivityResultContracts.PickVisualMedia()) {
        phone.profile.receive(it)
    }

    private fun choosePhoto() {
        phone.profile.pick {
            picker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
        }
    }
    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        prompt.end()
        if (it) phone.startDiscovery() else phone.permissionDenied()
    }

    private val joinPermission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        prompt.end()
        if (it) scanForDevices() else phone.permissionDenied()
    }

    private val groupPicker = registerForActivityResult(ActivityResultContracts.PickVisualMedia()) {
        phone.groups.photos.receive(it, phone.state.value.me)
    }

    private val cameraPhoto = registerForActivityResult(ActivityResultContracts.TakePicture()) {
        phone.files.captured(CaptureKind.Photo, it)
    }
    private val cameraVideo = registerForActivityResult(object : ActivityResultContracts.CaptureVideo() {
        override fun createIntent(context: android.content.Context, input: android.net.Uri): Intent =
            super.createIntent(context, input).putExtra(android.provider.MediaStore.EXTRA_SIZE_LIMIT, CaptureKind.Video.limit)
    }) {
        phone.files.captured(CaptureKind.Video, it)
    }

    private val driveFile = registerForActivityResult(ActivityResultContracts.OpenDocument()) {
        phone.drive.receive(DrivePicker.File, it)
    }
    private val driveFolder = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) {
        phone.drive.receive(DrivePicker.Folder, it)
    }
    private val driveSave = registerForActivityResult(ActivityResultContracts.CreateDocument("application/octet-stream")) {
        phone.drive.receive(DrivePicker.Export, it)
    }

    private val chooseDocuments = registerForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) {
        phone.files.receiveDocuments(it)
    }

    private val chooseFolder = registerForActivityResult(ActivityResultContracts.OpenDocumentTree()) {
        phone.files.receiveFolder(it)
    }

    private fun openCamera(kind: CaptureKind, output: android.net.Uri) {
        when (kind) {
            CaptureKind.Photo -> cameraPhoto.launch(output)
            CaptureKind.Video -> cameraVideo.launch(output)
        }
    }

    private fun chooseGroupPhoto() {
        groupPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
    }

    private fun scanForDevices() {
        val state = phone.state.value
        val entry = state.entry ?: return
        if (entry.form != AccountForm.Create || state.unlocking) return
        if (needsPermission()) prompt.launch { joinPermission.launch(LAN) } else phone.linking.scan(entry.hasAccounts)
    }

    // Platform enforcement starts with API 37 for apps targeting that SDK.
    private fun needsPermission() = Build.VERSION.SDK_INT >= 37 &&
        applicationInfo.targetSdkVersion >= 37 && checkSelfPermission(LAN) != PackageManager.PERMISSION_GRANTED

    private fun enableNearby() {
        if (needsPermission()) prompt.launch { permission.launch(LAN) } else phone.startDiscovery()
    }

    private fun receiveShare(source: Intent) {
        val action = source.action.orEmpty()
        if (action.startsWith(ALERT_TAP)) {
            setIntent(Intent(this, MainActivity::class.java))
            if (source.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY == 0) phone.alerts.tap(action)
            return
        }
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return
        // The next rotation must use only the in-memory, unconfirmed selection.
        setIntent(Intent(this, MainActivity::class.java))
        if (source.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY != 0) return
        phone.incomingShare()
        val input = readShare(source)
        if (input == null || !phone.shares.offer(input)) {
            android.widget.Toast.makeText(this, R.string.share_unavailable, android.widget.Toast.LENGTH_LONG).show()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        receiveShare(intent)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        if (savedInstanceState == null) receiveShare(intent)
        enableEdgeToEdge()
        setContent {
            val state by phone.state.collectAsStateWithLifecycle()
            AccountLanguage(state.appearance?.language) {
                val theme = AppTheme.from(state.appearance?.theme)
                val light = theme == AppTheme.Light || (theme == AppTheme.System && !isSystemInDarkTheme())
                val colors = when {
                    light -> LightColors
                    theme == AppTheme.OLED -> OledColors
                    else -> DarkColors
                }
                SideEffect {
                    WindowCompat.getInsetsController(window, window.decorView).apply {
                        isAppearanceLightStatusBars = light
                        isAppearanceLightNavigationBars = light
                    }
                }
                val scheme = if (light) lightColorScheme() else darkColorScheme()
                MaterialTheme(colorScheme = scheme.copy(
                    primary = colors.primary, onPrimary = colors.primary_foreground,
                    background = colors.conversation_surface, onBackground = colors.foreground,
                    surface = colors.card, onSurface = colors.foreground,
                    surfaceVariant = colors.muted, onSurfaceVariant = colors.muted_foreground,
                    outline = colors.border, outlineVariant = colors.border, error = colors.destructive,
                    primaryContainer = colors.bubble_own, onPrimaryContainer = colors.bubble_own_foreground,
                    surfaceContainer = colors.card,
                )) {
                    CompositionLocalProvider(LocalMeshColors provides colors, LocalPermissionTransition provides prompt) {
                        Surface(modifier = Modifier.fillMaxSize(), color = colors.conversation_surface) {
                            if (phone.live.covered) {
                                key(phone.live.coverGeneration) { LiveUnlock(phone) }
                                return@Surface
                            }
                            if (!phone.canDisplay(state)) return@Surface
                            Column(Modifier.safeDrawingPadding().imePadding()) {
                                state.problem?.let { problem ->
                                    TextButton(onClick = phone::dismissProblem, modifier = Modifier.fillMaxWidth()) {
                                        Text(stringResource(problem), color = colors.destructive, modifier = Modifier.padding(horizontal = 8.dp))
                                    }
                                }
                                BackHandler(enabled = state.peer != null, onBack = phone::back)
                                val join = phone.linking.joinView
                                val switching = phone.switching.view
                                val devices = phone.linking.devicesView
                                val profile = phone.profile.view
                                val security = phone.security.view
                                val drive = phone.drive.view
                                val attachment = phone.files.view
                                val identity = state.me
                                val archive = phone.archives.view
                                val call = phone.calls.view
                                val meeting = phone.calls.meetings.view
                                if (identity != null && meeting == null && drive == null && attachment == null && (call == null ||
                                    call.phase == CallPhase.Incoming || call.phase == CallPhase.Ended)) {
                                    phone.calls.sketch?.let { sketch ->
                                        key(sketch) { PreviousSketch(sketch, phone.calls, phone.files) }
                                    }
                                }
                                val share = phone.shares.review
                                if (identity != null && call != null) {
                                    key(call.lifetime) { CallScreen(call, phone.calls, phone.files) }
                                } else if (identity != null && meeting != null) {
                                    key(meeting.token) { MeetingScreen(meeting, phone.calls.meetings) }
                                } else if (join != null) {
                                    JoinAccount(join, phone.linking, ::scanForDevices)
                                } else if (identity == null && archive != null) {
                                    ArchiveScreen(archive, phone.archives)
                                } else if (identity == null) {
                                    key(state.lockGeneration, state.entry?.form) {
                                        Welcome(state, phone::unlock, phone::unlockOnDevice,
                                            ::scanForDevices, phone::selectForm, phone::retryAccounts, ::chooseArchive,
                                            if (share == null) null else phone.shares::close)
                                    }
                                } else if (drive != null) {
                                    DriveScreen(drive, phone.drive,
                                        pickFile = { driveFile.launch(arrayOf("*/*")) },
                                        pickFolder = { driveFolder.launch(null) },
                                        export = { driveSave.launch(it) })
                                } else if (attachment != null) {
                                    AttachmentScreen(attachment, phone.files, phone.forwarding,
                                        choose = { media ->
                                            if (media) chooseFile.launch(arrayOf("image/*"))
                                            else chooseDocuments.launch(arrayOf("*/*"))
                                        },
                                        folder = { chooseFolder.launch(null) },
                                        choosePack = { packFile.launch(arrayOf("application/zip", "application/x-zip-compressed", "application/octet-stream")) },
                                        save = { name -> saveFile.launch(name) }, camera = ::openCamera)
                                } else if (switching != null) {
                                    SwitchDevice(identity, switching, phone.switching)
                                } else if (devices != null) {
                                    LinkedDevices(state, devices, phone.linking, phone.switching, ::enableNearby)
                                } else if (profile != null) {
                                    EditProfile(profile, phone.profile, ::choosePhoto)
                                } else if (security != null) {
                                    AccountSecurityScreen(security, phone.security,
                                        offline = state.network == NetworkState.Off ||
                                            state.network == NetworkState.Denied || state.network == NetworkState.Failed,
                                        disconnect = { phone.stopDiscovery(); phone.security.open() },
                                    ) {
                                        recoveryFile.launch("Mesh-Talk-recovery.txt")
                                    }
                                } else if (share != null) {
                                    ShareScreen(share, identity, phone)
                                } else {
                                    val screens = rememberSaveableStateHolder()
                                    if (state.peer != null) Conversation(state, phone)
                                    else screens.SaveableStateProvider(identity.deviceId) {
                                        Home(state, phone, theme, ::enableNearby, ::chooseGroupPhoto)
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        client.callWindowStarted = true
        client.screenShare?.uncovered()
    }

    override fun onResume() {
        super.onResume()
        phone.alerts.recheck()
        phone.foregroundAccess(!needsPermission())
        client.callVisible = true
        client.screenShare?.resume()
    }

    override fun onUserLeaveHint() {
        // A fast Home / return can resume the Activity before onStop runs.
        if (!prompt.consumeLeaveHint() && client.screenShare?.floating != true) phone.leaveApp()
        super.onUserLeaveHint()
    }

    override fun onPause() {
        client.callVisible = false
        phone.foregroundAccess(null)
        prompt.end()
        super.onPause()
    }

    override fun onStop() {
        client.callWindowStarted = false
        if (!isChangingConfigurations) {
            val share = client.screenShare
            if (isFinishing || share?.covered(phone.hiddenCallLock()) != true) {
                share?.key?.let { share.stop(it) }
                if (isFinishing) phone.lock() else phone.stopped()
            }
        }
        super.onStop()
    }
}

internal data class MeshColors(
    val conversation_surface: Color, val foreground: Color, val card: Color,
    val composer_surface: Color, val primary: Color, val primary_foreground: Color,
    val muted: Color, val muted_foreground: Color, val border: Color, val bubble_own: Color,
    val bubble_own_foreground: Color, val presence_online: Color, val destructive: Color,
)

internal val LocalMeshColors = staticCompositionLocalOf { LightColors }
