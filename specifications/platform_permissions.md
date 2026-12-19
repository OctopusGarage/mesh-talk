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

Under notification and call settings, check screen capture, input, microphone,
camera and speech access without opening any device. Refresh on return or
select **Check again**. For Screen Recording or Accessibility, turn on the
installed Mesh Talk app in System Settings. If absent, drag the app icon
from the floating guide or use the system add button. Restart only if
prompted. A development binary outside an app bundle cannot offer the drag.

The guide follows the foreground System Settings window using its process
and bounds. The card sits below the detail pane when space permits, clamped
to the visible display. Missing geometry falls back to the screen bottom
without an arrow. The whole row starts a native file drag after two points
of movement. A drop only changes instructions. Check screen capture,
event posting and selection accessibility through their own native probes.
Return to chat and explicitly retry capture with the original hide choice.

A single guide owns a nonactivating card and a click-through arrow for up
to 90 seconds. Switching away pauses tracking and checks. Returning to
Mesh Talk, closing, locking, sleeping or changing sessions ends the guide.
While Settings is active, sample geometry at most every 400 ms when still
and up to 30 times per second with the mouse held. Check access every
1.5 seconds and after dragging. Allow one outstanding query of each kind.
No idle polling or persisted permission cache. Verify with a signed bundle on each supported macOS release, including
cancelled drags, existing entries, removal and restart. Recheck remote
approval independently after any interruption.

### Permissions and Configurations

1. **Entitlements**: The directly distributed desktop app keeps its existing non-containerized storage and networking behavior. The hardened runtime uses the camera and audio-input entitlements for calls.

2. **Code signing**: Local and release bundles use the same Tauri signing configuration. Release collection verifies the installed bundle identity inside the manual and updater payloads.

3. **Minimum System Version**: Specifies the minimum macOS version required to run the application.

### Secure Storage

Optional saved-session credentials use a device-local Keychain
item protected by the current Touch ID enrollment on supported macOS versions.

### Notifications

macOS notifications are delivered through `tauri-plugin-notification` (Notification Center).
