# Platform-Specific Permissions and Configurations

This document describes the platform-specific permissions and configurations implemented for Mesh-Talk to ensure proper operation across different operating systems.

> **Desktop networking (all platforms):** Mesh-Talk discovers peers via signed UDP
> **multicast** (group `224.0.0.167`, port `47474` by default) and connects over
> Noise-encrypted TCP on an OS-assigned port. The host firewall must permit UDP 47474
> and the chosen TCP port. For headless participants and post offices, see the
> [role-specific listener defaults](deployment_guide.md#running-the-node).
>
> **Local storage:** the desktop profile contains password-encrypted keystores,
> a SQLCipher database and encrypted managed media. See the
> [local storage design](../docs/ARCHITECTURE.md#local-storage-design).
> With **Stay signed in**, the app stores the resumable login credential separately
> in the platform credential store described below.

## Windows

### Permissions and Configurations

The Windows installer downloads the WebView2 bootstrapper. The checked-in
Tauri configuration selects SHA-256 and leaves the signing certificate and
timestamp server unset. For the published installer, follow the
[release verification procedure](../docs/updates.md#download-verification-and-installation).

### Secure Storage

Optional saved-session credentials use Windows Credential Manager.

### Notifications

Windows notifications are delivered through `tauri-plugin-notification` (the native
Windows toast system).

## Linux

### Permissions and Configurations

1. **Debian Package Dependencies**: The Linux configuration includes a section for specifying Debian package dependencies. Currently empty but can be extended as needed.

### Screenshots

Mesh-Talk prefers the desktop Screenshot portal. X11 desktops without that
capability can use the optional `xfce4-screenshooter` executable (Ubuntu package
of the same name). The fallback is enabled only for an actual X11 app window;
an XWayland display variable alone does not enable it for native Wayland apps.
Portal cancellation and capture errors never invoke a fallback. The helper uses
a private temporary PNG, a 15-second execution limit and a 128 MiB image limit;
temporary output is removed on success or failure. See the
[screenshot guide](../docs/help/topics/screenshots.md#platform-behavior).

### Secure Storage

Optional saved-session credentials use the Secret Service API.

### Notifications

Linux notifications are delivered through `tauri-plugin-notification` (D-Bus desktop
notifications).

## macOS

### Device permissions

Open **Settings → Permissions** to inspect access without opening devices.
The permission page never enables call, discovery or remote-control features.
Use the existing notification owner and login-item controller. Local Network
opens the privacy pane without claiming that discovery proves a grant.
Windows offers microphone and camera settings. Linux explains the desktop
prompt. In the browser, retry the original action after site permission
changes. Only the inactive scanner recovery sheet survives switching away.
A live or pending camera still stops when hidden.

On macOS, request microphone, camera, speech or photo access only from an
explicit action while the OS reports an undetermined state. Preserve limited
photo access. Restricted access has no request action. Unknown access is
not a denial. Screen capture, event posting and selection accessibility
have separate native probes. Boolean probes do not distinguish denial from
first use. Only packaged apps can offer the application bundle for dragging.
The native guide reports supported targets with the permission snapshot.
Use **Enable** for initial requests and unconfirmed device rows in Settings,
including notifications when promptable. Use **Manage** for granted or limited
access. Screen Recording tries the native request once per mounted settings
row. Recheck after the request and offer **Open Settings** if still unconfirmed.
Do not navigate automatically after refusal. Recheck event posting before
navigating for remote input. If Accessibility is already trusted, suppress
bundle drag and replacement and suggest restarting without inferring a grant.
Use one Accessibility row and review step for selection and remote input.
Both search terms lead there. When Accessibility is allowed but event posting
is unconfirmed, identify remote input in the status and recheck it on click.
Local Network uses **Enable** to reach its system pane without assuming a grant.
Recovery buttons identify the affected capability or open system settings.
Only show a drag handle and gesture instructions on a draggable native row
inside System Settings. Keep the initial grab point under the pointer as the
preview shrinks.

During an attended or prepared visit, offer screen capture recovery on
the local host after display preparation fails and input recovery after
control approval fails. A viewer, disconnected visit or invalid monitor
selection needs no local privacy action. Retry and control approval stay
explicit. For a video call that falls back to audio, offer camera settings
only on confirmed system denial. Do not open a camera after a grant.
Voice recording treats both NotAllowedError and SecurityError as blocked
microphone access.

The nonactivating guide follows the foreground System Settings process
and uses window bounds to estimate the inside bottom of the detail pane.
While initially hidden, reuse the 100 ms follow timer to wait for matching
window bounds at least 80 ms apart. After 1.5 seconds with no bounds,
fall back to the screen bottom without an arrow. A missing sample after
docking leaves the card in place. Move the card by its heading if needed.

Drag the Mesh Talk row at least two points or turn on the existing entry.
Lead with these instructions. A drop inside the Settings list can surface
the replacement hint even if macOS rejects a duplicate. Dropping over
another app with known Settings bounds keeps the initial guidance.
Right-click to reveal the app in Finder. If Mesh Talk is already on but
access is missing, drag **Replace old entry ↑** upward. Moving at least six
points primarily upward from that control explicitly starts a reset of
only this bundle and service. This step cannot be undone by cancelling
the drag. Hold until the app preview appears, then drop it into the list.
Only continue a successful reset with the original press still held in
the same foreground Settings visit. An early release leaves the ordinary
row available with a continuation hint. No new timer or synthetic input is used.

Clicking **Replace old entry** still works separately. Only a standalone
Screen Recording replacement issues a new system request. Accessibility
is shared by selection and input. The OS owns approval. If reset fails,
remove the old entry with the minus button and drag again. Never infer a
stale entry from a drop, access another app's decisions or reset on ordinary drag or drop.
On macOS 27.3 and later, guide users to choose the scope of app control.
Suppress drag and reset for both Accessibility and remote input so a partial
grant or an ask-every-time choice is preserved. See
[Apple's granular control changes](https://developer.apple.com/news?id=oqng0zjk).
Cross-app selection explicitly opens this guide before reading text if
Accessibility is missing. Select the text again after granting access.
Review pending permissions in Settings one at a time. Skipping and moving
to the next row only move focus, without requesting access. Media, photos, notifications and Local Network
show switch guidance only. Local Network skips grant polling. A drop is never a grant. On a verified transition
the card becomes a click-through confirmation for 2.4 seconds. Visible views
re-read current access on native invalidation and focus. Restart if prompted.
Return to chat and explicitly retry capture with the original hide choice.

A single guide owns a nonactivating card and a click-through arrow for up
to 90 seconds. Switching away pauses tracking and checks. Returning to
Mesh Talk, closing, locking, sleeping or changing sessions ends the guide.
While Settings is active, sample geometry at most every 400 ms when still
and up to 60 times per second with the mouse held. Check draggable
access every 750 ms, other observable access every 1.5 seconds, and
recheck once after release (250 ms, coalesced). Allow one outstanding
query of each kind. A single user-confirmed repair process is asked to
terminate after five seconds and remains admitted until it exits.
No idle polling or persisted permission cache. Verify with a signed bundle on each supported macOS release, including
cancelled drags, existing entries, removal and restart. Recheck remote
approval independently after any interruption.

### Keep permissions after updates

On a user-owned, updater-enabled Mac installation, **Settings → Permissions →
Keep permissions after updates** offers an optional machine-local signature.
Enable before granting permissions when possible. Changing signing identity
may require granting access again. macOS decides each grant and may still
prompt periodically. The status describes the signature only. Device rows
always use their own native probes.

Enabling or removing requires confirmation, an unlocked main window and
device-owner authentication. Enabling requests user trust for code signing
only. The private key stays in the login keychain. Removing returns the app
to ad hoc signing and targets only its own certificate and private key.
Check Keychain Access if cleanup is interrupted. A missing key, revoked
trust or locked keychain pauses local installation. Unlock the keychain
and retry, or remove and enable again to start with a new identity.

Use the [in-app updater](../docs/updates.md#local-macos-signing) to retain
the signature. A manual replacement supplies its own signature. Remove the
local certificate before a planned manual replacement. This choice belongs
to the Mac installation and OS user, independent of the WebView and chat
account. It never resets a privacy entry or grants access to a device.

### Permissions and Configurations

1. **Entitlements**: The directly distributed desktop app keeps its existing non-containerized storage and networking behavior. The hardened runtime uses the camera and audio-input entitlements for calls.

2. **Code signing**: Local and release bundles use the same Tauri signing configuration. Release collection verifies the installed bundle identity inside the manual and updater payloads.

3. **Minimum System Version**: Specifies the minimum macOS version required to run the application.

### Secure Storage

Optional saved-session credentials use a device-local Keychain
item protected by the current Touch ID enrollment on supported macOS versions.

### Notifications

macOS notifications are delivered through `tauri-plugin-notification` (Notification Center).
