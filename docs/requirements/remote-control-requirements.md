# Remote control across linked computers and the mobile PWA

**Status** — Experimental desktop viewing and single-display Mac and Windows control. The [roadmap](../roadmap.md#remote-computer-control)
sets the sequence. Phase 1 is PC-to-PC. The mobile PWA becomes a controller
later. No remote desktop capability or relay provider is implied by today's
phone pairing, window sharing or post-office access.

## Attended viewing prototype

For a read-only session, choose **View screen**. Enable voice
and video calls on both linked desktops and open Message Yourself → Devices
on each. A certified device may retain a direct or live post-office route
after public presence expires. The device list keeps its offline label
and last observation while allowing a manual attempt over that route.
The online count, roster visibility window and host permissions stay
unchanged. Use online presence as a fallback only for a matching
same-account peer that omits both route flags. Show **No known route**
when neither path is known. This describes local routing evidence and
says nothing about the other computer's permissions or software version. On the sharing PC choose
**Prepare to share** next to the viewer. Within one minute, choose **View
screen** next to the host on the viewing PC. Check the device ID on the
host and select **Choose screen or window**. Use the system picker to
approve a single display or window. No microphone, camera or input channel
is requested. While sharing an attended read-only visit, the host can
choose another window or monitor with the picker. Cancellation keeps the
old source. Success releases it without extending the deadline. Closing
during selection or replacement discards the new track. Prepared grants
and keyboard/mouse control never follow a source change.
During input setup, distinguish pending permission from active control
and view-only sharing. The host can switch to view only while the channel
is pending. This cancels late input. Pending permission alone never
enables the clipboard.
Close either dialog to stop. Leaving the conversation also
unmounts the session. After a failed attempt, **Retry** starts a new
negotiation with the same device ID and repeats membership checks. Requests for input require fresh
controller authentication. An attended host must be waiting again. A
prepared host can keep its original permission and deadline.

A matching stop from the selected computer ends the visit without offering
a retry. Do not infer whether the user declined, revoked or closed the window.
A disconnected or failed WebRTC connection releases input and media immediately
and offers a manual retry. After playback has started the visible viewer
attempts a fresh visit after 2.5 seconds, or when the network comes
online within 30 seconds if offline. A prepared host can signal
`interrupted` for that visit over authenticated signaling. The frame has
only an ID and type. Older receivers may ignore it. A matching stop, local
close, visibility change, new visit, revocation or runtime teardown cancels
pending recovery. No polling runs. Never retry a failed setup, a failed
verification, a user stop or a playback error automatically. Only another established visit can trigger another retry. Wait 5 and 10
seconds on the next two interruptions, then require manual retry. Always release
old input first. A control visit requires fresh controller authentication.
A downgraded session reconnects read-only. The host grant deadline never
moves. An attended host still needs to approve the fresh request. Distinguish
the one-minute setup timeout from the selected visit limit, including when
a resumed WebView processes an event before the overdue timer. These outcomes
use the existing visit deadline and connection events. They add no idle work or signaling fields.

In **Settings → Notifications → Remote viewing**, show the last 20 completed
visits for the current local user, newest first. Start counting at sharing
on the host and the first displayed frame on the viewer. Omit unanswered
requests and failed setup. Record only the other device ID, direction,
local start and end times, highest access actually enabled, initial media
route and local outcome. A later downgrade cannot erase earlier control.
Clear the list on explicit removal or chat runtime teardown. Keep it in
memory only, outside message history, synchronization and diagnostics.
A new login or WebView reload starts with an empty list.

The prepared host can observe a closed data channel before the authenticated
stop arrives. Release input and media immediately and report connection loss
until the matching stop confirms the peer ended the visit. The grant's
existing replay table associates each of at most 128 IDs with a local
symbol. Only the interrupted row for that symbol can be corrected while
the grant is live. The lookup scans at most 20 rows on a matching stop.
It adds no polling or grace period. A cleared row stays cleared and the
next session keeps its own authority.

If the local browser reports TURN allocation quota exhaustion (486), keep
trying the other candidates in the same negotiation. Show the quota error
when gathering fails or the connection fails or expires during setup. Do not
infer quota exhaustion from an unreachable server, store server addresses
from error events, replace a peer stop or retry automatically. A successful
visit must report later connection loss normally.

When gathering ends without a candidate and the browser reported 701 for
a TURN URL, advise checking network and proxy settings on that computer.
Do not assume the proxy caused the failure. A STUN error or an event with
no URL cannot establish a TURN failure. A confirmed quota rejection takes
precedence. Discard the reachability hint if gathering succeeds. The hint
uses the existing error callback and adds no probes, timers or retries.

Use the existing authenticated device signaling and configured call ICE
servers. The `linked-view/1` prefix distinguishes this exchange from voice
and video calls. It can travel on a direct channel or through the live, sealed
post-office call relay. Both paths require a certified sibling with matching
identity keys and a verified announcement for the same account. Direct
sessions check the announcement exchanged during the Noise handshake before
sending or accepting an offer. Relayed sessions check the local signed roster
entry before dialing, again before submission and on receipt. Missing proof
or a different account blocks the exchange even if both device keys match.
The relay never stores requests for offline delivery. These checks use local
evidence. They do not propagate desktop unlink events across computers.
To withdraw prepared access, stop sharing on the host.
Each endpoint reads connection statistics once on entering sharing or
viewing. Show TURN if either selected candidate is a relay. Otherwise show
direct with a mapped address for a server-reflexive or peer-reflexive
candidate, and direct for a host pair. Keep only the classification.
This describes the initial WebRTC path, independent of signaling and any
underlying VPN. A connection loss ends control before recovery creates a new visit.
See [office configuration](../network/post-office-federation.md#one-to-one-call-deployment)
for the opt-in issuer, fallback budget and managed overrides.
Ignore late results and mark missing statistics as unknown in recent visits.
The viewer supports fit and scrollable actual size. Only the selected
device can answer. Recheck the linked-device
inventory before negotiation and before sending SDP. A missing device,
lost inventory, disabled calls, or runtime teardown retires the session.
A picker that resolves after cancellation must release all returned tracks.

One active session per desktop, a 60-second setup deadline, 15 fps capture
ceiling and 10-minute default viewing limit bound the experiment.
After connection the host uses the initial selected candidate pair to
request a balanced trade-off between resolution and frame rate. Cap a single
encoding at 4 Mbps and 15 fps for direct paths or 2 Mbps and 10 fps for TURN.
Keep stricter limits. WebRTC manages congestion. Missing statistics or
unsupported parameters leave the browser defaults in place. No periodic
route sampling is added. These ceilings are not measured throughput. The
attended picker grant is ephemeral. Saved approval uses the separate policy
below. No idle polling or background capture is required. Verify first
decoded frame, native picker behavior, host stop, lock, sleep and return
to idle on each platform before claiming support. Physical desktop and
cross-network acceptance below remain pending.

Keep remote viewing marked **Experimental** in Early Access, Settings,
device actions and the session dialog. Stage metadata grants no permission.

## Prepare a computer before leaving

On the PC you want to control, open **Message Yourself → Devices → Remote
access settings**. With calls off, this opens the voice and video calls
switch. Turn it on to reveal **Remote viewing**. With calls on, the
shortcut focuses **Remote viewing** directly. Opening the settings never
starts capture or authorizes a device. This shortcut works even when the
other PC has no current route. You can also go to **Settings → Notifications
→ Calls**.

Choose **Devices** to load linked PCs and their names on demand. If either
read fails or takes ten seconds, retry with **Devices**. Changing accounts,
restarting the local session, disabling calls or receiving a device or name
update clears pending and displayed choices. Reload and select the exact
linked PC again. A discarded choice cannot open the system picker.

Check the full device ID, then choose the screen or window to share. Cancelling
the picker clears the selection. After approval, the host checks membership
again before accepting visits. A system picker is required once for
this grant. Keep the host running, unlocked and awake. The host banner shows
the device name selected in Settings, its ID and the local expiry time.
The name is a display hint. Authorization always uses the selected device identity.
Check that it says viewing is allowed before
leaving. On the other PC, use Message Yourself → Devices → View screen.

The host accepts fresh requests from that PC for eight hours by default, including
after closing Settings, changing conversations or ending a viewing session.
On macOS and Windows, a native capture registration holds a system-awake
lease when **Keep computer awake** is enabled. The lease ends with the
registration, subject to a short release grace period. Lock, display sleep or power
interruption still retire the grant and end control eligibility.
On those hosts one local daily window with selected weekdays can gate native
capture. Outside the window, new registrations are denied. An active registration
checks the clock every 30 seconds. Saving a change to the window or keep-awake
setting wakes the registration's existing retirement task. This ends the visit
and clears any active picker grant. Saved approval remains available for a new
eligible visit. Linux portal viewing has no equivalent native capture registration.

Linux can request a best-effort system wake 0–60 minutes before the configured
window using the operating system's alarm capability. Availability depends on
host permissions, firmware and power policy. A wake alarm grants no access.
Linux shows the wake controls and their time window. macOS and Windows show
the native capture window and keep-awake controls.
Choose a window of 1, 8, 24 or 168 hours or allow access until stopped
or locked. Each visit defaults to ten minutes. Choose 30, 60 or 240 minutes
or the rest of the grant. The earlier deadline wins. The host validates
these choices before opening the picker and again at native registration.
The authenticated answer carries optional `visitMinutes` for a nondefault
visit. Zero means no additional visit timer. A default answer omits the
field for compatibility. Use updated peers for other limits. An attended
visit retains its ten-minute limit. The window never slides
on reconnect. The banner and Settings show the current activity separately
from the rights allowed on future visits. During setup or sharing, **End session**
disconnects only that visit, releases any held input and keeps the selected
capture and original deadline. A late click cannot end a replacement visit.
Closing the viewer also releases its connection. **Revoke access** on the
host ends the grant and requires a new local selection. Closing an attended
dialog remains a separate one-session operation.

The grant lives only alongside its selected capture. The original video track
is disabled between visits, but the OS may keep its capture indicator active
and consume resources. One session at a time uses a clone. Verify live pixels
after reconnect, including after minimizing and restoring. Limit each grant
to 128 distinct offers.

Subscribe to device changes before the first membership read. Keep the
grant unavailable to incoming requests through local approval and a fresh
membership check after the native prompt. Device changes and negotiation
share one in-flight roster read per grant. Coalesce changes during the read
into one follow-up before using its result. The first read and any follow-ups
share one ten-second deadline. An overdue reply cannot extend the grant,
even if the WebView delivers it before the timeout callback. A timed-out
native read retains its shared capacity slot until it finishes.
Check again before answering.
A missing device or failed read retires the entire grant, including its
selected capture and native token. Restoring membership cannot revive it.
A late result from a retired grant cannot cancel a replacement.

Measure setup, visits, the selected grant and device reads against both
wall time and monotonic elapsed time. At each admission check, use the larger
elapsed interval. If either clock precedes its starting value, treat the
deadline as expired. This covers a paused elapsed clock during suspend and
a wall clock adjustment while a timer is delayed. Keep the original displayed
expiry and existing timers. No additional polling is required.

Stop on failed membership refresh, system capture
end, calls disabled, app lock, runtime replacement, page exit or expiry.
A delayed picker or ICE result cannot restore access. No picker grant is synchronized
or restored after restart. There is no new idle poll. Measure capture power,
memory, expiry while backgrounded and return to idle on native hosts.

### Saved access and monitor switching

On macOS 14+ or Windows, sign in, enable calls and open the experimental
remote access settings. Choose a linked PC and a visit limit. **Allow control
after restart** is a separate, opt-in permission for **all displays connected
at approval**. Confirm locally. It lasts until revoked. The timed picker
option remains available for temporary access. Neither mode starts the app,
signs in, unlocks the computer or changes OS permissions.

The host stores one policy per local owner in the OS credential store.
It binds the account, host device, peer ID and public keys, visit limit and
display identities, positions and dimensions. After sign-in, read this
policy once and check permissions and membership. An unavailable policy
can be retried or revoked. Never persist frames, input, visit identifiers,
live tokens or passwords in this item. **End session** preserves the policy.
**Revoke access** disconnects and deletes it. A failed delete must be retried.
Turning calls off or locking blocks visits without deleting the policy.

On the controller choose **Display** during a visit. The primary screen
is first, followed by the other displays in coordinate order. A switch
ends the current visit and releases any drag. Reauthenticate for control.
The new offer selects a zero-based monitor, and the answer advertises
the count (1–8). Old peers default to the first screen. Reject unknown
indices or changed layouts. A new local approval is required for a new
layout. Pointer coordinates use the approved origin, including negative
offsets. Keyboard events follow OS focus. Click the intended window first.

Only an admitted visit creates a native capture. ScreenCaptureKit on Mac
and xcap on Windows supply a canvas video track. Allow one native frame
in flight and wait at least 125 ms after decoding before requesting another.
Limit the long edge to 1920 pixels. Recheck session authority before and
after capture. Abort cancels subsequent requests and discards late results.
Verify restart, revoke while capturing, switch during drag, duplicate-size
displays, mixed DPI, unplug, OS lock and return to idle on isolated hosts.
Physical performance and platform acceptance remain open.

## Experimental desktop input

Use a Mac or Windows host and a linked macOS, Windows or Linux desktop
controller. Enable calls on both. On a Mac host, grant Mesh Talk
Accessibility and screen recording access in System Settings. On Windows,
use the local console and verify your Mesh Talk password on the host.
Connect one display for picker-based control. Sharing a window remains view-only.
The host must be signed in and awake. Only enable input for a PC trusted to interact with the entire desktop.

- Before leaving, choose **Allow control for 8 hours** for the exact PC in
  the remote viewing settings. Select the entire monitor and authenticate
  locally. The grant includes viewing. A **View screen** visit remains
  read-only even with this grant.
- On the controller, choose **Remote control** under Message Yourself →
  Devices. Verify the target ID, then authenticate on the controller.
  For one-time approval, the host first selects **Prepare to share**, then
  **Allow keyboard and mouse** when the request arrives. The host can choose
  ordinary viewing instead. An existing read-only session cannot upgrade.
- Wait for the keyboard and mouse indicator. Click the picture to focus
  keyboard input. Use primary or secondary click, drag, vertical scrolling,
  printable keys, editing and arrow keys, and standard select all, copy,
  paste, cut, undo and save shortcuts on the host. These shortcuts act on the host clipboard.
  When both ends advertise text support in their first control heartbeat,
  either user can explicitly send plain text and the recipient can choose
  to copy it under local sensitive-copy settings. Keep one pending offer
  for up to 30 seconds, with at most 1,024 UTF-16 code units and no NUL.
  Drop further offers while one is pending. Clear it on disconnect or
  downgrade. Never write automatically, log the text or forward it to
  native input. A controller with desktop access can interact with the
  host UI, so trust it with the contents of the host clipboard. Esc closes the viewer locally. Composition via an IME,
  arbitrary modifier chords and reserved system keys are outside this build.
- **Switch to view only** retires the input grant between visits, during
  negotiation or during control. It preserves the original viewing deadline.
  Late data channels and subsequent visits cannot restore input.
  **Revoke access** releases the capture and input. Control requires a new
  explicit authorization after downgrade. A closed app never restores a picker grant.
  Linux hosts support only viewing. Browser and mobile clients do not
  expose controller actions. Verify each desktop pairing before deployment.

### Linux viewing checks

Use a WebRTC-enabled WebKitGTK build with the [private call runtime](../updates.md#manual-package-size-budgets),
a working ScreenCast portal and the PipeWire GStreamer plugin. A desktop
that exposes only `getDisplayMedia` cannot negotiate a visit. Select one
screen or window in the portal and approve the display-only request in the
unlocked app. Preparing access uses the same flow once. Later visits reuse
the live selection until it ends or the grant expires.

WebKitGTK can omit `displaySurface`. Only native Linux linked viewing
accepts this omission. Explicit browser surfaces, multiple tracks and
mixed audio requests must fail. Neither an omitted surface nor a portal
selection identifies a monitor for input. Ordinary call window sharing
still requires positive window identification.

On an isolated host, deny the portal, then deny the application prompt.
Neither case may send video. Repeat with a successful selection, verify
a changing test pattern on the other PC, stop sharing in the portal,
and check that the PipeWire link disappears. Repeat with shared memory
and DMA buffers. Confirm that locking during approval prevents a late
response from starting a visit. A live track alone does not prove frames
are flowing.

### Windows host checks

The Windows host creates one hidden message window on the UI thread while
the picker grant exists. Registration must succeed within five seconds.
Session changes, display changes, sleep and screen power loss retire the
grant. Only a [console display notification](https://learn.microsoft.com/en-us/windows/win32/power/power-setting-guids)
with the expected GUID, a DWORD payload and the full value `PowerMonitorOn`
preserves access on a power setting change. A dimmed screen or malformed
notification ends access. Closing a previous observer cannot close a replacement. The local
password verification must refer to the original capture generation.
Require a single active monitor on the local default desktop. Reject input
while local modifiers are down. Use Ctrl for the supported shortcuts.
Keep the app at normal privilege. Elevated applications and the secure
desktop are outside the supported scope.

From a Windows developer shell, run the background-only observer and event
fixture. It substitutes a recorder for every input post and simulates the
desktop queries. Before sending any session notification, simulate a console
switch, a secure desktop, an unreadable desktop name and an unavailable
display mode. Each case must reject both pointer and keyboard input without
recording an event. The hidden window and its notification registrations are
real. Send synthetic lock, logoff, suspend, resume, display and power
messages only to the fixture window. Each interruption must retire the
matching generation once and permit the next registration.
Verify the system picker, lock, drag cancellation, display scaling and
typing separately with a test account on an isolated interactive desktop.

```powershell
cl /nologo /W4 src-tauri/windows/LinkedInputTests.c user32.lib wtsapi32.lib /Fe:linked-input-tests.exe
.\linked-input-tests.exe
```

### Input admission and verification

Report approval failures on the computer where they occur. A device read
failure calls for reloading **Devices**. If the picker fails, check screen
recording permissions. If the host selects a window for control, release
it and explain how to select an entire monitor or explicitly start a
view-only session. Never silently downgrade a rejected approval into sharing.
For native input refusal, check the single-monitor requirement, Mac
Accessibility and local verification. Controller verification failure
must offer a fresh attempt without sending an offer.

Preserve the first reason that ended preparation across late picker,
membership and verification replies. Explicit revocation clears the
pending attempt without a failure alert. Retrying starts with an empty
device selection. Keep the reason local to the attempt. The peer receives
only the ordinary stop for an existing request. Never transmit native
error strings. No additional polls or persistent records are needed.

The controller verifies one local desktop user for each fresh control
request. macOS uses system authentication. Windows and Linux use the local
Mesh Talk password prompt. Only the local verification command takes the
credential. No credential or reusable host token enters signaling. The
command checks the selected certified sibling, both identity keys, call
settings and desktop session across verification. Cancellation, app lock,
a replaced session or failed verification must prevent the offer. Check
this with a rejected prompt and a repeated request on each platform.

The controller explicitly requests an ordered WebRTC data channel on its
authenticated video connection. The channel label includes the visit ID.
A host without input approval closes that channel. Neither mailbox delivery
nor the call signal carries input. The host keeps its random native token
out of the channel. The native authorization records the desktop session,
app lock revision, controller keys, selected display geometry and expiry.
Only one visit can consume it at a time. The controller becomes interactive
after a decoded frame from the current live video track and a challenge
from the admitted host. Ignore late frame callbacks from previous streams.
If the receiver reports a mute during viewing, end the visit. Recheck
the track immediately before sending each action, since the track can be
muted or ended before the browser dispatches its event. During control,
require a presented frame from the attached player before forwarding input.
Keep one outstanding video frame callback and record only the latest
presentation deadline. Accept a presentation timestamp less than one
millisecond ahead of the local clock, clamping it to callback receipt time.
Reject larger future offsets and non-finite values. The existing control heartbeat and each input check
that the picture is less than two seconds old. A late callback cannot revive
an expired visit. Ignore input while playback is paused. End control if
presentation cannot be observed. Downgrading or closing cancels the callback.
Ordinary viewing adds no callback or timer.

The viewer shows decoded pixel dimensions alongside the selected route.
Update them on media load and intrinsic size changes only. Clear them when
detaching the player. Report stalled playback separately from connection or
permission failures and offer a fresh attempt. When the player cannot
observe presentation, direct the user to the separate view-only action.

This conservative limit can end a visit if a static desktop stops producing
frames or the WebView throttles background playback. Check a stationary
desktop on each native capture stack. Repeated presentations of identical
stale pixels from a stalled upstream capture cannot be detected here.

A challenge every second bounds accepted input age to under two seconds.
After 3.5 seconds of silence, neither side may refresh control with a
late packet, even if the heartbeat timer has yet to run. Compare both
local wall time and monotonic elapsed time. Reject negative ages and
enforce the earlier cutoff. Recheck the challenge and the 800 ms local
queue budget immediately before forwarding input to native code.
The host checks order, limits input JSON to 512 characters (6,400 for escaped clipboard envelopes), serializes
at most 16 pending events and rejects local IPC delayed over 800 ms.
The sender stops above 8 KiB of buffered data. Native visits expire after
four seconds of silence or at the configured visit or grant deadline, whichever comes first.

Native input inherits the selected access window from display registration.
Completing a local approval prompt never starts a new window. At approval,
on every packet and at watchdog wake, compare the applicable wall and
monotonic elapsed times. Use the earlier cutoff and reject clock rollback
past the corresponding start. A heartbeat can refresh only the silence
limit. When the next expected event arrives late or its display becomes
unavailable, release any owned drag and retire the visit, even if the
WebView has yet to process a disconnect. An obsolete session or sequence
cannot release a replacement visit. These checks add no timer or idle work.

An end command can reach the native grant before a pending begin command
finishes runtime admission. Under the same grant lock, consume the visit ID
on the first begin or cancellation. A delayed begin must fail before
creating a watchdog or taking the active slot. Duplicate cancellations
consume no additional capacity. Keep at most 128 distinct 36-byte IDs
per grant, with no eviction or carryover to a new grant. Ending a different
visit must leave the active drag and its watchdog intact.

On normal release, use the final pointer coordinates even if the controller skipped a move.
Before sending a primary press, the controller must confirm that the
viewer captured the pointer. Refusal ends the visit without sending the
press. End the visit if capture is lost mid-drag, the window loses focus
during a drag or the primary button disappears from the pressed buttons
before release. Ignore other pointers during a drag. Release any local
capture on downgrade or disconnect. The existing input listeners own this
check and run only during active control.
If native input fails, retire that visit immediately.
On interruption, attempt only a button release at the current cursor position
for a drag owned by the visit. Never replay the last remote coordinates.
Reject a changed monitor, unavailable console,
secure input, stale visit or wrong owner. Measure native capture and
per-event costs separately. No input timer runs before a visit. While the Mac picker grant exists,
observe sleep, screen sleep, session deactivation, screen lock and display
configuration changes. Retire native authority before notifying the WebView.
An old observer callback cannot affect the next capture. A muted or ended
picker track or active sending clone revokes the entire grant. Check both
tracks at use, including the existing control heartbeat and the final check
before queued input enters native IPC. Media events can arrive late. Check
again before returning a grant to ready, before stopping the clone locally.
A disabled original between visits remains valid. Do not start an idle poll.
Restoring the source cannot restore a revoked grant. A fresh local selection
is required.

For two computers, prepare the [physical media fixture](../testing-feedback-loop.md#explicit-physical-network-acceptance).
Set both `MESH_TALK_PHYSICAL_MEDIA=1` and `MESH_TEST_LINKED_VIEW=1` and run
`npx playwright test e2e/call-media-physical.spec.ts --workers=1` in
`frontend/`. Run separately for LAN and Tailscale. Verify rejection before
pairing, adoption of the same account after restarting the SDKs, and the
selected addresses on both peers. Each direction prepares one grant.
Disconnect during a drag, reconnect with control, then downgrade and verify
that the third control request only receives video. Stop sharing locally.
Check both local activity lists after each visit against the selected peer
and ICE pair. The second visit retains its original control scope after the
downgrade and the third records viewing only. Clear the viewer list and
verify that the host retains all three entries in reverse order.
The headless browsers substitute a synthetic camera and a simulated input
sink. Pairing, authenticated signaling and the WebRTC connection cross the
machines. A tailnet route can use the same underlying LAN. Neither run
establishes separate public NATs or native OS input effects.

To check returned pixels with a real display track, use the opt-in Xvfb
case in an isolated Linux VM. Install Xvfb, xauth and the Chromium build
matching Playwright. Use a private executable wrapper like the following
with the absolute Chrome path. Keep automatic source selection inside
the disposable display. Never pass these flags to a shared desktop.

```sh
#!/bin/sh
set -eu
exec xvfb-run -a -s '-screen 0 1024x640x24 -nolisten tcp' \
  /path/to/chrome --auto-select-desktop-capture-source='Entire screen' \
  --window-position=0,0 --window-size=1024,640 "$@"
```

From `frontend/`, set `SDK_TEST_BINARY` to the
[core test executable](../network/post-office-federation.md#one-to-one-call-deployment).
The wrapper runs once per browser. Preserve Playwright's separate profiles
and debugging pipes. This mode selects only the direct display scenario.

```sh
MESH_TEST_LINKED_VIEW=1 MESH_TALK_TURN_MEDIA=1 MESH_TEST_TURN_LOOPBACK=1 \
MESH_TALK_TURN_SDK_HOST="$SDK_TEST_BINARY" \
MESH_TEST_XVFB_CHROMIUM=/path/to/wrapper \
npx playwright test e2e/call-media-turn.spec.ts --workers=1
```

Require a stationary red display across four seconds of control, then a
green frame after dragging 50 CSS pixels on a half-size letterboxed view.
The host checks a 100-pixel displacement from the monitor center. Typing
`k` must change the host text field and return a blue frame. Verify blue
again on a new read-only visit after downgrade. The fixture sends its
first drag and test letter to the host page through Playwright. This
covers display capture, scaling, WebRTC and browser interaction. Native
input, OS permissions and mixed-DPI hardware still need platform checks.

The opt-in TURN test in the frontend validation contract uses two headless
browsers and substitutes capture and the native input sink. With the Rust
host it exercises real office signaling, credentials, video, input and
downgrade. Same-machine runs check direct media without ICE servers, forced
TURN and blocked TURN. The Docker variant puts the browsers on separate
internal networks with a third transit network shared by the relays. Leave
the browser's default ICE policy in place there. First request control with
no ICE servers. The sites must fail to connect. Repeat with UDP TURN and
with TCP TURN listeners that reject UDP client traffic. Confirm both relay
addresses and the local TURN transport on the initial view and after each
reconnect. The TCP case still uses UDP between relays. Neither a missing
route nor denied relay transit may deliver a frame or begin native input.

For RC-02 across two physical sites, verify that the underlying route crosses
the sites during the visits. A pair of tailnet addresses alone is insufficient.
Repeat the three visits in both directions with relay-only ICE in the test
browser. Check both selected candidate types, TURN server, client transport,
DTLS, decoded frames, input scope and the local activity on each visit.
Record whether the listener was reached through a private overlay or the
public internet and whether the office issued the credentials. A TURN
listener on a tailnet does not establish public TURN reachability.

Test UDP and TCP separately with the normal browser proxy settings first.
If a TCP port check succeeds but the browser gathers no relay candidate,
compare browser ICE errors with allocations at the listener. Check the
browser's proxy route to the listener. A successful TCP socket check alone
cannot establish a WebRTC connection. If policy allows a comparison using a
disposable direct browser profile, record it separately and keep the default
profile failure visible. Leave system proxy settings unchanged.

If the site supports both transports, repeat with the
[paired TURN URLs](../network/post-office-federation.md#one-to-one-call-deployment).
Keep relay-only ICE for this check. When one transport fails, verify that
the other can still carry the visit without a second request. A 701 for
one URL must not end a working visit. Reverse the controller and host roles
to check that both can obtain allocations from the shared pool.

For the dual NAT variant, use a disposable Linux Docker environment and
set `MESH_TALK_TEST_NAT_IMAGE` to a trusted, locally built image containing
`sh`, `sleep`, `ip` (iproute2) and `iptables` with conntrack, DNAT and SNAT support.
The image must run as root in the test namespaces. Only the two gateway
containers and one short-lived route helper per client need `NET_ADMIN`.
The fixture uses internal networks only, with no host port publishing.
Set `SDK_TEST_BINARY` to the absolute path of the
[core test executable](../network/post-office-federation.md#one-to-one-call-deployment)
and `GATEWAY_IMAGE` to the local image name. Run from `frontend/` with
`MESH_TEST_TURN_LOOPBACK` unset.

```sh
MESH_TEST_LINKED_VIEW=1 MESH_TALK_TURN_MEDIA=1 \
MESH_TALK_TURN_SDK_HOST="$SDK_TEST_BINARY" \
MESH_TALK_TEST_NAT_IMAGE="$GATEWAY_IMAGE" \
npx playwright test e2e/call-media-turn.spec.ts --workers=1
```

Both TURN servers attach only to transit. Each browser has a route to
its own listener through a separate gateway. Docker can drop packets with
off-subnet destinations on internal bridges. For the selected TURN endpoint,
the route helper maps the destination to the gateway’s LAN address and the
gateway restores the original listener before filtering and source NAT.
Only the selected transport
to that listener and established replies may cross the gateway. Check
the `nat-counters` attachment for distinct translated source addresses and
positive flow and return packet counts on **both** gateways. Without ICE
servers both counts must stay zero. When relay transit is denied, clients
must still reach their own TURN servers without receiving media or input.
Together with selected relay pairs and input assertions, this exercises
restrictive source NAT on the WebRTC path. The SDK signaling fixture
runs outside those namespaces. Public WAN performance, independent ISP
networks and native desktop behavior still require physical verification.

For RC-08, install coturn and set `SDK_TEST_BINARY` as above. From
`frontend/`, run the loopback fixture with the current SDK test executable.

```sh
MESH_TEST_LINKED_VIEW=1 MESH_TALK_TURN_MEDIA=1 MESH_TEST_TURN_LOOPBACK=1 \
MESH_TALK_TURN_SDK_HOST="$SDK_TEST_BINARY" \
npx playwright test e2e/call-media-turn.spec.ts --workers=1 -g quota
```

Reserve the viewer relay's only allocation in an independent browser context.
Request control with relay-only ICE. While the quota is occupied the same
SDK sends a message and a 512 KiB file over a direct loopback path to a
third account. Check the recipient's authenticated message and exported
bytes after deleting the original. Require a quota-specific failure without
an offer, video or input. Restart the test listener with normal capacity
at the same address. Only an explicit retry may request fresh credentials.
Verify a selected relay pair, decoded frames and cleanup after revocation.
This checks isolation of ordinary messaging from a media allocation limit.
It does not measure public relay throughput or disk quotas for offline mail.

For RC-09, check both endpoints before granting access, during control,
between visits and after revocation. The physical fixture records the
observed counts in each visit's `controlling` and `released` samples.
The third visit is view-only and has no controlling sample. The loopback
fixture also checks cleanup after quota rejection, capture loss and
interrupted input. Inspect the original track and channel handles even if
the player has been removed.

| Checkpoint | Controller | Host |
| --- | --- | --- |
| Before preparation and after revocation | No live resources | No live resources |
| Between visits | No live resources | One disabled source and one display observer |
| Active control | One receiving track, player, connection and data channel | One disabled source, observer, sending clone, connection, data channel and input session |

A closed connection alone does not demonstrate track cleanup. These
counts cover browser objects and simulated native registrations. Measure
native hooks, memory and power separately on isolated desktops.

In the direct case, loop one two-tone source frame. Check both halves of the
received picture, advancing decode counts and active input over at least
four seconds before dragging. This exercises repeated fresh frames with
identical content. It does not establish the native picker’s idle frame rate.
In the capture-loss case, end only the host's real sending clone during
a drag. Keep the original live and omit the end notification. Check that
the next key never reaches the simulated input sink, the input session
ends, the original stops and the host returns to idle without a grant.

With the primary mouse button held, pause only the receiving player
on the direct path and verify its track remains live and unmuted. For
the relayed path, pause one test relay during the drag.
The host must retire the input visit without receiving a button-up. Restore
transit, recheck the original grant and confirm a fresh request accepts
new input without replaying keys typed during the outage. On the direct
route, force pointer capture to throw on the next press. Verify that the
host ends input without another button-down and that a fresh visit can
click and type. Downgrading
must keep the next visit read-only. In direct mode, remove the controller
from the simulated host roster and deliver a device invalidation. Check
that the player closes and the host releases capture. The SDK signaling
fixture remains linked and does not test propagation of a signed removal.
These tests check the command to end
input. Verify the actual button release on the host separately. Neither
topology establishes public NAT traversal.

The Mac event fixture intercepts posting at compile time and inspects real
CoreGraphics events. It also runs the native display check against simulated
permission, session, secure input and display states before notifications
arrive. Each ineligible state must return zero. Restoring the simulated state
must return the original display ID and bounds. This checks eligibility only
and cannot restore a retired grant. The fixture posts sleep, screen sleep, session deactivation
and display changes in process. The simulated lock uses a private notification
center so other applications never receive a synthetic lock. Verify cleanup
after each interruption and rejection of stale teardown. Run it from the
repository root on a Mac.

```sh
mkdir -p tmp
clang -fobjc-arc -Wall -Werror -framework AppKit -framework ApplicationServices -framework Carbon src-tauri/macos/LinkedInputTests.m -o tmp/linked-input-test
tmp/linked-input-test
```

Neither fixture establishes installed-app permission behavior, native
application response, OS lock and sleep transitions or WAN performance.
Use isolated test machines for the following physical acceptance checks.

## User outcome and scope

From a laptop, I can select my other computer by name, verify which machine
answered, see its screen and use its keyboard and pointer. This should work
at home and across two private networks without configuring inbound port
forwarding. I can tell who is connected and stop the session at either end.

| Milestone              | Controller                   | Host                                          | Completion evidence                                                                                       |
| ---------------------- | ---------------------------- | --------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| Phase 1, local         | Native desktop               | Another certified desktop on the same account | A chosen display updates live and authorized input changes the intended application.                      |
| Phase 1, cross-network | Native desktop               | Same host behind a different NAT              | Repeat the interaction without an inbound port mapping, including a case where direct connectivity fails. |
| Later, mobile          | Paired PWA in the foreground | An explicitly authorized desktop              | Touch, text entry, interruption and revocation work on real phones.                                       |

Support both local confirmation and pre-authorization in Phase 1.
The [access decision](#unattended-access-decision) covers an empty home
office. A LAN demonstration alone does not complete Phase 1.

Exclude access to other accounts, controlling a phone, system login screens,
privilege prompts, background services before sign-in, wake on demand,
remote shell access and automatic file or clipboard sharing from Phase 1.

## Phase 1 experience

1. **Choose a computer.** Open Message Yourself → Devices. Show the device
   name, platform and last observation. Distinguish this PC, offline, unsupported
   version, access disabled and no usable route. Never infer permission or
   live reachability from a green presence indicator.
2. **Request access.** Select View screen or Request control. Show the exact
   target and whether an external relay may be used. A request has a short
   expiry. The controller can cancel while waiting.
3. **Check the host grant.** If a valid pre-authorization covers the exact request, proceed. Otherwise, on the unlocked host, show the requesting device,
   fingerprint, requested rights and display selector. Offer Deny, View only
   and Allow control when permitted. A request for viewing cannot silently
   gain input rights. Check native permissions before starting capture.
4. **Interact.** Show the host name, active rights, connection type, image
   quality and Disconnect. Support fit, actual size, scrolling, pointer
   movement, clicks, drag, wheel, typing and common shortcuts. Keep a local
   escape gesture. Never send local unlock credentials or reserved system keys.
5. **Stay in control.** Keep an unmistakable host indicator with the controller
   name, Pause input, Stop and Revoke. Local input and Stop remain usable.
   Permit one controller per host initially. Reject competing requests
   without replacing the active session.
6. **Finish.** Both sides show who ended the session or why it failed.
   Release held keys and buttons, stop capture, close streams, clear pending
   input and release relay allocations. Reconnecting requires a new session and a fresh check of the host grant.

For multiple displays, start with one host-selected display. Preserve pointer
alignment across scaling, letterboxing, mixed DPI and resolution changes.
Suspend input while geometry is stale. If the display disappears, stop
sharing until the host chooses again. Never expand the capture area silently.

## Session authority and failure handling

The host owns access. Use [linked-device identity](../help/topics/link-devices.md)
to identify both endpoints. Require a current same-account certificate, the
exact host and controller keys, local host policy and a live session grant.
Pairing, a chat grant, a tailnet route and a mailbox grant each have narrower
purposes. None authorizes screen capture or input.

- Keep remote access off by default. Store host policy locally per user and
  device outside synchronized preferences. Keep session grants in memory.
  Newly linked or restored devices need their own approval.
- Bind approval to the authenticated endpoints, fresh session ID, scope,
  selected display and expiry. Authenticate the negotiated media endpoints.
  Reject altered, duplicate, expired, out-of-order or previous-session input.
  Never queue controls in chat, account sync, the PWA outbox or office custody.
- Recheck authority before capture and input. Revocation cancels pending
  work and ends active access. Do not hold a grant lock while waiting for
  human approval, media setup or network I/O. Late success cannot reopen a
  canceled session.
- On app or OS lock, sign-out, account switch, permission loss, sleep,
  session expiry or lost connectivity, stop input immediately on detection
  and end capture. Use a bounded liveness deadline for silent partitions.
  On resume, show the reason and offer a fresh request. Never replay input.
- Distinguish denied, timed out, canceled, unsupported, blocked by the OS,
  no route, relay unavailable and media stalled. Report connected only
  after the controller decodes a fresh frame. Show control enabled only
  after the host confirms input permission.
- Retain bounded local activity metadata for device, time, scope, route
  class and outcome. Exclude frames, keystrokes, clipboard contents, tokens
  and connection secrets from logs, diagnostics and support exports.

### Unattended access decision

The owner must be able to authorize a specific PC before leaving home.
Default to off. Keep one-time approval and an explicit pre-authorized mode.
The current picker-backed grant covers viewing and, with separate local
approval on a Mac or Windows PC, input. Apply the following requirements before releasing
persistent access or graduating interactive access from experimental status.

1. The local desktop host owns the policy. Store it outside synced preferences
   under the local user, account and exact host public key. Each entry binds
   one controller key, permitted display, view or input scope, expiration and
   revision. Require local identity verification for any expansion. Permit
   immediate local revocation without the missing controller.
2. At startup restore policy only after sign-in. Recheck native permissions,
   lock state and the selected display. Mark access unavailable if any check
   fails. Never substitute the primary display. Grant persistence alone
   cannot restore a WebView capture after restart.
3. On each request authenticate the live controller, bind a fresh session
   to both devices and the policy revision, and negotiate only approved
   capabilities. Require local verification on the controller before control.
   Recheck at capture and input commit. Keep admission independent of the
   chat window and relay operator.
4. On revocation advance the revision, reject new work, retire pending
   approvals and close active streams. Release pressed keys and buttons.
   Network loss ends a session even if the policy remains valid. Reconnect
   through fresh admission after the route returns. Never replay input.
5. Verify from two networks with nobody at the host. Test a second visit,
   a denied third device, a restored device with a new key, expiry during
   negotiation, disabling while active, app lock, permission removal,
   restart and a stale reconnect after revocation. Verify local Stop works
   during network loss and the host remains usable without a relay.

## Connectivity across private networks

Separate **signaling** (finding a live peer and negotiating a session) from
**media and input** (carrying pixels and interaction). Reuse the
[communication contracts](../architecture/communication-channels.md) and evaluate the
existing call media stack. Current [window sharing](../help/topics/calls.md#share-a-window)
does not establish full-display capture or native input permission.

Prefer an authenticated direct path when policy permits. Respect relay-only
privacy settings before advertising addresses. If direct setup fails, use
only an approved fallback. Show the selected path and explain any required
external service. Preserve local operation during public infrastructure outages.

### Option A — Extend the public Cloudflare post office

Evaluate the [public post office](../network/post-office-federation.md#browser-access-and-public-post-office)
as the entry point so both PCs can initiate outbound connections. Add an
explicit live-session capability for short-lived invitations, replies and
route negotiation. Require a currently reachable host. Never deliver a
stale invitation after it comes online.

For WebRTC, evaluate [Cloudflare Realtime TURN](https://developers.cloudflare.com/realtime/turn/)
for relaying media and input when direct negotiation fails. Compare this
with a dedicated live forwarding service operated alongside the office.
The existing mailbox API supplies no evidence of interactive throughput.
Keep relay credentials short-lived and scoped. The office may coordinate
access to relay capacity but cannot approve control or decrypt the session.

Measure public egress per session-hour, operator cost, concurrent sessions,
regional latency and abuse limits. Isolate relay quotas and queues from
ordinary mailbox delivery. Exhaustion must produce a clear error and leave
chat usable. Offer a self-hosted path where deployment policy requires it.

### Option B — Optional embedded Tailscale

Follow the [built-in Tailscale evaluation](../roadmap.md#built-in-tailscale-for-cross-network-connectivity).
First establish a baseline with an existing approved tailnet. Then evaluate
an opt-in app-managed node on each PC. Compare direct connections and
[relay fallback](https://tailscale.com/docs/reference/connection-types)
under restrictive NAT and blocked UDP. Verify that the negotiated media
actually traverses the intended path.

Document who manages enrollment, coordination, network policy, node expiry,
revocation and removal. Scope connectivity to the intended application.
Compare clean-install steps, package growth, updates, startup, idle resource
use and behavior after sign-out. Preserve Mesh Talk identity and consent
even when both endpoints are reachable on the tailnet.

### Selection criteria

Prototype both paths against the same PC pair, workload and network
conditions. Prioritize the public-office experiment for reuse by a future
browser controller. Keep the provider choice open. Phase 1 needs one proven
external route, not two production integrations.

| Question                          | Evidence to record for each route                                                                                                    |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Can a new user connect?           | Setup steps, accounts required, time to first decoded frame, success rate and reason for each failure.                               |
| Can the user work comfortably?    | Median and p95 input-to-visible-response latency, frame rate, stalls and text readability during typing, scrolling and window moves. |
| Does fallback actually work?      | Selected signaling and media paths on LAN, separate NATs, restrictive NAT, blocked UDP and relay outage.                             |
| What does it cost?                | CPU, memory, bandwidth, relay bytes and cost per hour, package size and return to idle after disconnect.                             |
| Who can observe or revoke access? | Address exposure, relay-visible metadata, credential lifetime and time until revoked input is rejected.                              |

Record hardware, OS versions, display resolution, network impairment and
sample counts. Agree numerical release thresholds from prototype results
before rollout. Do not claim support based on signaling success alone.

## Later PWA controller

Add Devices beside the existing phone pairing experience. Start with the
paired computer. Show other linked PCs only when each can independently
authenticate and approve the phone. A forwarding computer cannot delegate
its own control rights. Keep messaging available on older gateways.

- Reuse the phone key, gateway identity challenge and HTTPS origin checks.
  Add separate capability negotiation and session authorization. Keep
  account-chat, office mailbox and remote access grants independent.
- Treat the origin that publishes PWA scripts as part of the trust boundary.
  Review deployment access, cached revisions, browser storage loss and
  re-enrollment before enabling control. Revoking a phone must invalidate
  its active remote sessions. Explain remaining grants at other hosts.
- Provide view-only first, then pinch zoom, pan, touch pointer, drag,
  secondary click and software keyboard. Distinguish gestures that move
  the viewport from gestures sent to the PC.
- On backgrounding, page reload or screen lock, suspend input and close the
  session. The host deadline must also work when the browser disappears
  without sending a close event. Test installed iOS and Android clients,
  network changes and interrupted sessions. Do not assume a browser can
  join an embedded desktop tailnet.

## Separate follow-up capabilities

| Capability    | User outcome and permission boundary                                                                                                                                        |
| ------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Device status | Request a fresh, minimal status snapshot or ring a selected PC. Keep device management separate from viewing its screen.                                                    |
| Remote files  | Browse host-selected directories read-only first. Authorize uploads and mutations separately. Verify completed bytes and support cancellation.                              |
| Clipboard     | Explicitly send or retrieve selected content. No continuous capture or automatic synchronization.                                                                           |
| Agent tasks   | Start an approved task in a selected workspace, follow progress, cancel and retrieve results. Define expiry, deduplication and approval independently of interactive input. |

## Phase 1 acceptance checklist

Run each supported controller/host direction on real desktops. Publish the
tested macOS, Windows and Linux combinations and any view-only restrictions.
Use test accounts and isolated machines for native input tests.

| ID    | Scenario                                                                  | Required result                                                                                                                       |
| ----- | ------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| RC-01 | Two linked PCs on LAN with public services unavailable                    | Select the correct PC, see live changes, type a test phrase, drag a window and disconnect locally.                                    |
| RC-02 | Separate private networks, no inbound port configuration                  | Complete RC-01. Force direct failure and repeat through the approved relay with observed media-path evidence.                         |
| RC-03 | Wrong account, replaced device key, revoked controller or chat-only grant | Reject before capture or input. No other linked device receives the request.                                                          |
| RC-04 | View-only approval, denied escalation, concurrent controller              | Viewing remains scoped. No unauthorized click or key changes the host.                                                                |
| RC-05 | Cancel during approval, expire while offline, replay after reconnect      | No late prompt, capture, input or resurrected session.                                                                                |
| RC-06 | Stop or revoke during a drag, lock, sleep, crash or lose the route        | Release input, stop frames, reclaim resources and require fresh approval.                                                             |
| RC-07 | Mixed DPI, display removal, denied native permissions                     | Correct targeting or a safe pause with actionable recovery. No fallback capture of another display.                                   |
| RC-08 | Relay quota exhausted during simultaneous chat and transfer               | Report failure, preserve messaging and avoid unbounded buffering or retries.                                                          |
| RC-09 | Repeated sessions and idle recovery                                       | No capture or input hooks at startup or idle. Bound active queues, discard stale frames and verify return to baseline after teardown. |

Apply the [performance checklist](../performance-requirements.md#apply-to-every-feature)
and [network acceptance boundaries](../network-design-reference.md). Record
unverified combinations explicitly. Browser acceptance belongs to the later
mobile milestone.
