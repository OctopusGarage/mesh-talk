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

The guide uses one nonactivating panel, dismissed on app switch, session
change, sleep or after 90 seconds. While visible it checks only the selected
capability every 1.5 seconds with at most one native probe in flight.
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
