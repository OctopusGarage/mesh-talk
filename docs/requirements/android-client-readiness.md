# Android client readiness

This is a design option, not a shipping claim. The supported mobile design
uses the [paired PWA](../help/topics/link-devices.md). Reopen a native port when
measured device limitations justify the extra runtime, distribution and
support costs. Examples include managed local discovery, durable transfers
or integration with system file and notification controls.

## Pick the smallest useful port

Keep the existing account and device certificate model. First prove pairing,
foreground discovery, a two-way text conversation with a second desktop,
return to the list and reconnection after an address change. Keep the
[mobile acceptance matrix](mobile-architecture-decisions.md#acceptance-matrix).
Independent account creation, background delivery, call support, file sharing
and release signing each need their own decision and evidence.

| Candidate | Reuse | First risk to measure |
| --- | --- | --- |
| Tauri mobile shell | Existing TypeScript interactions and Rust commands | Desktop-only plugins and filesystem assumptions, WebView behavior and start cost |
| Native Android UI over a narrow Rust binding | Core protocol, SDK and account rules | Cancellation, ownership, platform lifecycle and duplicated presentation logic |
| Rust-first mobile UI such as Dioxus | Rust domain models and business logic | Mobile accessibility, platform bridges, tooling and maintenance |

## Port checklist

- Audit the mobile entry point, generated project, application ID and target
  dependencies. Isolate desktop window, tray, single-instance, autostart,
  keyring and installer integrations behind explicit capabilities. A Tauri
  runtime alone does not imply desktop features.
- Use app-private paths and a platform-backed credential policy. Verify
  account separation, key invalidation, reinstall, backup/restore and
  revocation. Never copy a browser's live session or save its login password.
- Compare platform DNS-SD with the existing signed discovery owner. Test
  multicast filtering, permission denial, Wi-Fi changes, suspended sockets
  and battery use. Limit any multicast lock to the discovery lifetime.
  Keep endpoint discovery separate from authentication.
- Define foreground and background contracts separately. Prove notification
  permission, opaque wakeups, revocation, process death and return to idle.
  No promise of a continuously running background mesh.
- Use platform pickers and scoped streams for attachments. Exercise cancel,
  low space, interruption and resume. Do not assume desktop file paths.
- Keep list and chat navigation single-pane on narrow screens. Test system
  Back, rotation, safe areas, font scaling, keyboard, 320–400 px widths,
  dialogs, 44 px touch targets, and tap or long-press alternatives to hover.
  Hide unsupported desktop commands. Test media permissions and calls
  independently before exposing them.

## Packaging gate

After choosing a runtime, pin the build toolchain and check in the appropriate
project configuration. A manual CI job can install Java, Android SDK/NDK,
a Rust target such as aarch64-linux-android and any required frontend tooling.
Build an internal APK first. Verify application identity, signatures, install,
upgrade with retained chat state, architecture coverage and uninstall behavior.
Keep release signing credentials protected outside the repository. Store
distribution and app bundles are separate release decisions.

Require physical Android evidence for discovery, paired chat, network changes,
screen-off recovery and permission denial. A hosted build or an emulator alone
cannot close these gates. Record device, OS, topology and observed outcomes
without exporting message bodies, account keys or enrollment links.
