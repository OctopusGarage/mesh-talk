# Android client readiness

Use these checks to evaluate the [internal Android APK](../architecture/android-client-design.md#build-the-rust-library-into-the-apk).
The current mobile preview uses the [paired PWA](../help/topics/link-devices.md#pair-a-phone-with-the-browser-gateway-preview).
The native experiment tests a distinct requirement, direct LAN chat between
independent devices with no browser gateway. All Android gates below are open.

## Repeatable development checks

- Run `cargo test --locked -p mesh-talk-mobile-ffi --lib` for exclusive profile
  access, interrupted admission, readback, conversation identity and shutdown.
  The loopback test supplies signed peer announcements directly and relaxes
  the physical-interface filter only for its two local participants. It
  exercises encrypted TCP delivery independently of multicast and Wi-Fi.
- Run `./android-native/gradlew -p android-native :app:testDebugUnitTest` for
  UTF-8 limits, retries, edits and changing reply targets. Use
  `:app:connectedDebugAndroidTest` on an isolated ARM64 Android test device for
  actual library loading, encrypted draft recovery and invalid credentials.
  The binding test uses its own temporary directory under app-private storage.
- Follow the [APK build and install steps](../architecture/android-client-design.md#build-the-rust-library-into-the-apk)
  for UI and network checks. Preserve the signed candidate and record build
  type, ABI, OS, device models and router isolation policy with field evidence.

## Pick the smallest useful port

Start with an internal ARM64 APK. Use two physical phones with fresh profiles
and distinct accounts, an existing desktop with a third account and a router
with client isolation disabled. Disconnect the router from the internet,
disable cellular fallback and stop all post offices. Keep each peer's original
account and device identity for comparison across restarts.

| Gate | Exercise | Required observation |
| --- | --- | --- |
| P0. Embedded runtime | Load the optimized native library, create a profile, save a draft and kill the process. Reopen offline, then try an invalid credential. | The same device restores the draft. A failed unlock exposes no protected data and creates no replacement account. |
| P1. Phone to phone | Turn off the desktop. Start the phones in both orders. Discover by signed multicast, send unique text and reply from the normal conversation. | Verify both bodies, ordering, one visible copy per endpoint and recipient confirmation. Record that the direct path worked without a gateway, relay or manual address. |
| P2. Desktop interoperability | Repeat with an independently built supported desktop. Switch the phone's Wi-Fi address, rejoin and send again. | The ordinary desktop conversation shows the same phone account. Both sides can initiate and reply without new enrollment or changes to desktop wire formats. |
| P3. Recovery | Interrupt the sender after local acceptance and before the UI sees the result. Relaunch, retry, then deliberately send the same text as a new action. | The retry resolves to the original logical ID. The deliberate second send has a distinct ID. A stale session cannot commit into a different profile. |
| P4. Optional capabilities | Qualify each independent extension below with its own permissions, failures and recovery. | Only proven capabilities are advertised or exposed. Disabling them preserves the direct path. |
| P5. Distribution | Run the [packaging gate](#packaging-gate) on the candidate intended for users. | The installed app retains identity and encrypted data across a signed upgrade. |

## Port checklist

Apply these checks to the first independent client. Include Rust loopback
tests for protocol and recovery behavior, Kotlin binding tests for session
ownership and headless Android tests for UI transitions. Use physical devices
for the radio, power and process-lifetime results.

| Perturbation | Pass condition |
| --- | --- |
| Block multicast only, then isolate Wi-Fi clients completely. | Authorized unicast recovery works when permitted. With no route, a known recipient's accepted message stays pending and arrives once after reconnection. A cached name never proves presence. |
| Enable cellular alongside Wi-Fi without internet. Change DHCP lease, switch to a hotspot, then enable a VPN. | Observe the selected network and interface changes. Respect LAN scope, visibility and VPN policy. Old routes lose authority. No extra discovery worker survives. |
| Deny local network access, grant it, then revoke it during chat. | History and drafts remain available after unlock. LAN traffic stops on revocation. A later grant resumes discovery once with the same profile. |
| Lock the phone, rotate repeatedly, force process death and return offline. | No stale screen or alert consumes another user's work. Release multicast locks and callbacks. Restore committed drafts and catch up once after unlock and reconnect. |
| Invalidate the unlock key, interrupt a write or exhaust storage. | Preserve recoverable files. Report an actionable failure without claiming acceptance, recreating identities or silently resetting the session. |

### Phone experience

Run these checks during P1 and P2 against the
[desktop and mobile design](../architecture/android-client-design.md#desktop-and-mobile-experience).

- **First use.** Give a new tester a fresh install on the test LAN. Observe
  whether they can find a peer, send a message, explain its status and reply
  without coaching, network configuration or a desktop pairing step. Record
  where they hesitate or need help.
- **Visual consistency.** Capture the same sample list, conversation, reply
  and pending, confirmed and failed sends on desktop and Android in light,
  dark and OLED themes. Compare hierarchy, surfaces, bubble direction and
  status meanings across hosts. Use a separate screenshot baseline per host
  to catch regressions in layout and clipping.
- **Touch and accessibility.** At widths of 320–400 dp, open two conversations
  with identical display names. Increase font size, open the keyboard,
  rotate and press Back. Verify one pane, touch targets within safe areas,
  screen reader labels and alternatives to hover. Check the draft, scroll
  anchor and unread state in each chat.
- **Responsiveness.** On the same physical phone and populated profile,
  repeat cold launch, warm resume, opening a chat, typing, scrolling and
  sending. Repeat while loading history and with an unreachable peer. Record
  sample count, display refresh rate, missed frames and p95 input-to-display
  latency for typing and the pending bubble. Check for lost input, jumps
  and duplicate bubbles. Establish a [baseline](../performance-requirements.md#qualifying-a-measurement)
  with the first optimized build before setting numerical limits.

Measure time to a usable list, peak memory and bytes read at cold start.
Compare idle CPU, wakeups, network traffic and battery on the same device
over equal intervals before, during and after chat. Record discovery latency,
local acceptance time and recipient confirmation separately. Repeat after a
network change and with a slow UI consumer. Verify the
[resource limits](../architecture/android-client-design.md#session-lifetime-and-resource-limits)
after work drains. Record remaining gaps alongside the measurements.

### Qualify extensions independently

- **Routed chat.** Put peers on separate subnets with an allowed route or
  VPN, no shared multicast and all offices off. Supply a reachable address,
  verify the peer and exchange replies directly. Remove the route, send to
  the known peer and confirm the message stays pending. Restore the route
  and verify one delivery. Repeat with an identity mismatch and require rejection.
- **Office client.** Block direct peer traffic. Allow both peers to reach
  one authorized office with directory introductions disabled. Stop the
  known recipient, confirm encrypted custody, restart the office, then
  reconnect the recipient. Verify one copy and a separate recipient
  confirmation. Disable office use and verify that a new send stays
  pending while the direct path is blocked. Never host an office on the phone.
- **Linked phone.** Use the [mobile acceptance matrix](mobile-architecture-decisions.md#acceptance-matrix)
  with the enrolling desktop, another account and an independent office.
  Verify the [authority model](../architecture/android-client-design.md#identity-storage-and-device-loss)
  against a revoked phone, a stale peer and an older desktop. Check that
  another authorized device still works.
- **Notifications.** Test permission denial, duplicate opaque wakeups,
  process death and revoked access. A wake alone grants no content access.
  Record screen-off delays and battery cost by device and OS.
- **Groups, files and calls.** Test membership loss during catch-up. Use system
  pickers and scoped streams. Exercise cancellation, low space, interruption
  and resume. Qualify media permissions and resource release separately.

## Packaging gate

Use the [native build design](../architecture/android-client-design.md#build-the-rust-library-into-the-apk).
Check each supported ABI, native library loading, 16 KB page compatibility,
application ID, version code, signing certificate and checksum. Confirm that
the release path refuses missing credentials. Test a clean install, a signed
upgrade with queued messages, rejection of a mismatched signer, uninstall,
reinstall and automatic backup or device transfer. Require explicit recovery
before restoring protected data to a new installation.

Establish an Android baseline for [package size](../updates.md#manual-package-size-budgets).
Report download bytes and installed footprint separately for the same ABI and
format. Keep signing credentials outside the repository.

Attach results to the candidate review or CI artifacts. Record revision, build
variant, device model, OS, peer versions, topology, permissions and outcomes.
Exclude message bodies, account keys, credentials and enrollment links.
