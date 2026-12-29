# Direct calls and group voice meetings

Calling is on by default. If the call buttons are missing, check **More → Settings → Notifications & calls → Voice & video calls**. An upgrade keeps a previously saved off setting. The same switch controls group voice meetings.

## Start a call

1. Open a direct conversation and choose **Voice call** or **Video call**.
2. Grant microphone or camera access when the operating system asks.

## Call another browser device on your account

Open the verified device chat on both phones or tablets. Both devices need
the same public post office with live calls enabled.
Select **Audio call** in each chat. On first use, choose **Test microphone
locally** and allow browser access. This checks the microphone briefly
without sending sound.

Each time you open the call panel, **Audio route** starts at **Direct only**.
If the devices cannot reach each other, check the office name on both devices.
Choose **Prefer direct, allow relay** to let WebRTC use a relay when needed,
or **Relay only** to require one. Both options let that office supply TURN
servers for this call. These servers can see your IP address. Your operator
must enable TURN for each participating device that requests it. If approval
fails, check with the operator or choose **Direct only** and retry.

On one device, choose **Allow a call for up to 20 seconds**. On the other, choose
**Call this device**. Keep both pages visible. Audio starts when connected.
Choose **Hang up** to stop. If setup expires, open a new window for the
call by choosing **Allow a call for up to 20 seconds** again.

## Answer on any device

Calling a contact rings their known, reachable devices with calling enabled.
On supported versions, a device with calling turned off reports that setting
without ringing. If all reachable devices report this setting, the caller sees
that calling is disabled.
The call shows the same account photo as the conversation when a photo is
available. It stays with the contact whichever device answers.
Choose **Accept** on the device you want to use. The first answer received by
the caller selects that device for the conversation. During pickup, a device
can repeat its request if confirmation is delayed. Only the selected device
receives confirmation and starts capture on supported versions. The other devices stop
ringing when the cancellation arrives and show **Answered on another device**
on supported versions. **Decline** dismisses the invitation on that device.
Other devices can still answer. An offline device receives no queued call
when it signs back in after the call ends. While the caller is still ringing, a newly discovered reachable device on the same account can join the invitation.

## Direct call history

After an answered call, open the direct conversation to see its direction, voice or video type, and duration. Timing begins when the peer connection connects. An accepted call that fails during setup shows a failure without a duration. If the application exits during a connected call, the saved entry can show an interruption with unknown duration. Each participating device records its own observation. Linked devices that support call history receive it through account history sync when enabled.

## Group voice meetings

Open an existing group with members reachable directly or through a call-capable post office. Start a voice
meeting from the group, or choose to join an available meeting. Each participant
needs calling enabled and must choose to join before the app
requests microphone access. Invitations go to up to 64 known reachable group
devices and expire after two minutes. After joining, a participant can introduce reachable group devices to the initiator. The initiator checks membership and sends each additional invitation. A headphones
indicator beside the group name identifies an available invitation. Open that
group and choose **Join group voice**. On the initiating device, **Waiting for
others to join** means an invitation was sent. The other member still needs to
open the group and join. If no other group device is reachable, the app explains
this before opening the microphone.

Select the phone button to start group voice. The app counts reachable
accounts, counting linked devices once when it knows the account. It normally
uses WebRTC for up to four participants and distributed audio for five to
eight. Both limits include you. All eligible devices can still receive an
invitation, but only one device per account can join.

If distributed audio cannot start or has no local publication route, the app
uses WebRTC when available. When you call the same group with the same
reachable devices again within ten minutes, a small turnout, trouble receiving
audio or a participant reporting missing audio support can also favor WebRTC.
This uses only the last meeting in this app session.

The eight-device mode requires every participant to support the updated
audio key exchange. The app cannot detect every older client in advance.
The mode stays fixed after the invitation is sent. If someone cannot join,
end the meeting and retry with **Call with older clients**.

To choose for one call, right-click the phone button. Choose **Start a group
call** for up to eight devices, or **Call with older clients** for up to four
when someone uses an earlier app version. Selecting an option starts the call.
The next call uses automatic selection again.

In the eight-device mode, each speaker publishes one encrypted audio track.
An enrolled site post office can distribute it to listeners. When several
listeners select the same remote office, a single upstream subscription serves
that site. You can speak and listen without sharing your connection.

To help carry other members' encrypted audio, open **Settings → Notifications & calls**
and enable calls. Then open **Network assistance** and choose **Group call assistance**. This choice stays with your account on this device. Turning off **Help other members** also blocks temporary sharing. Compatibility meetings require group call assistance to relay media for others.

- **Off** is the default. You can still allow sharing for one meeting.
- **Automatic (recommended)** waits for a stable, unrestricted network and
  sufficient power. It pauses on poor call quality and retries after recovery.
- **Always allow** makes this device available even on metered networks or low
  battery. Sharing can increase upload traffic and power use.

During a meeting, open **…** beside the call status to change sharing for this
meeting only. The network icon replaces **…** while this device is forwarding
audio. Open it to stop sharing without leaving. An available device may never
need to forward anything, especially when a site office is available.

New listeners must be accepted group members. Leaving, disabling calls, or
locking the session releases audio resources. See
[site configuration](https://github.com/OctopusGarage/mesh-talk/blob/7320bfd01e55d8faddd62fa1929ea7094fc441a2/docs/network/post-office-federation.md#distribute-conference-audio-at-a-site).

In the four-device mode, devices use WebRTC. Each device
establishes a separate audio connection to each other participant and plays their
audio locally. These connections can use the site's configured STUN/TURN servers
when direct media is unavailable. Meeting invitations and negotiation can use the same live post-office routes as personal calls when both devices run a client that supports group signaling. Both devices check accepted membership in the specified group. In a meeting with three or more participating devices, a member with routes to both endpoints can also carry their sealed negotiation and encrypted media. Both endpoints grant the same meeting connection before the member forwards media. Microphones and playback stay on the endpoints.
Existing group membership is required. A working group chat can coexist with
a blocked direct audio connection, for example on a Wi-Fi network that isolates
clients.

If a connection fails, two devices that support recovery can renegotiate that pair with fresh site ICE settings. A short disconnection gets time to recover on its own. Other participants keep their audio connections during the retry. When a connected pair sees sustained loss or high latency, supporting devices can test another route while the original audio keeps playing. The offerer compares both streams and asks the peer to switch after the alternate delivers better audio statistics.

Leaving releases your microphone. If the initiator leaves, existing
connections can continue and new joins pause.

## Check microphone and camera

With calling enabled, stay in **Settings → Notifications & calls** and use
**Microphone & camera**. Choose **Test microphone** or **Test camera** separately.
Opening Settings does not request device access. Microphone checking shows the
input level without playing your voice through the speakers. Camera checking
shows a muted preview; a camera failure does not prevent a microphone check.

Use **Stop check** when finished. Leaving the category, closing Settings, locking,
signing out, disabling calling or starting a call releases the check's devices.
Checks are unavailable during an active or incoming/outgoing call.

On Linux, the desktop asks before granting microphone or camera access. Choose
**Yes** to allow the devices named in the prompt for that request. A microphone
check can succeed on a WebKitGTK build that lacks WebRTC. Use **Check local
media connection** to verify that the installed desktop can also receive media.

**Advanced diagnostics** is collapsed by default. With a device check running,
**Check local media connection** verifies advancing received audio samples or
decoded video frames through a same-app WebRTC connection. A track event alone
is not a passing result. This checks this computer's local media reception; it
does not establish another device's reachability, speaker output or call quality.
Permission, device availability and timeout failures include retry guidance.

## Availability and retry

A one-to-one call can ring over a direct device route or a call-capable post
office directory. Both participants need calling enabled. Relayed
signaling requires current directory participation and permission to send and
receive through the offices. A mailbox-only or legacy route cannot ring a
device. **Check connection** opens the connection troubleshooting view. The
caller sees **Ringing** after a supporting destination device acknowledges the
invitation. On a cold route, the caller allows up to 45 seconds for invitation delivery and its first acknowledgment. The first acknowledgment starts a separate 20-second wait on the caller. If the return route is temporarily unavailable during pickup, the
answering device can resend its prepared answer once while the call is active.
Hanging up cancels the retry. Media connectivity is checked separately.

Capture, connection and unanswered/connection-timeout failures remain visible
until dismissed. **Retry** is offered for an outgoing call in the same signed-in
session and uses the latest discovered devices and routes. Technical details
are available separately from the explanation. Incoming-call failures can open
connection troubleshooting without creating an outgoing call automatically.

## Media playback and cleanup

Voice calls play the remote audio even when neither side has a camera. Video calls
fall back to microphone capture if the local camera cannot be opened. Either participant can still see the other participant’s camera; a remote stream without
video still has an unmuted player. Local video previews stay muted to avoid echo.
Replacing a stream or closing its view pauses playback and detaches the old stream.
Hangup and media connection failure stop local capture and close the peer
connection. A failed media connection shows the call failure notice.

If a Windows device can ring its contact but the call times out after the contact accepts, check inbound access for the **running Mesh-Talk executable** on the active network profile. Signaling needs a return path to the caller. An explicit Windows Firewall block on the executable takes precedence over an allow rule.

## Share a window

If you are in a voice call, end it and start a one-to-one video call to share a window. During an established one-to-one video call, choose **Share window** when the app offers it. The control requires a client with window capture and an outgoing video track negotiated for the call. Select one application window in the system picker. The shared window replaces your outgoing camera picture. Your microphone setting still applies, and sharing does not capture system audio.

If the Mac window picker never appears, check Mesh-Talk’s Screen Recording access in the macOS privacy settings. Mesh-Talk uses the system window picker on macOS 14 and later. Earlier Mac versions can receive and enlarge a shared window.

**Sharing a window** appears while your window is being sent. Choose **Stop sharing**, close the shared window, or use the system stop control to end the share. The call restores the camera to its previous state. Hanging up, losing the call, or locking the app ends the capture. If the picker returns a display or browser tab, choose a window instead.

On the receiving device, choose **Expand video** to use the app window for the presentation. Your own preview is hidden in this view so it does not cover the shared content. Use the preview control to bring it back. **Restore view** or **Esc** returns to the call layout. For small text, choose **Actual size (1:1)** and scroll the received frame. Keyboard users can focus the picture and use the arrow keys. **Fit to view** shows the whole frame again. These controls only change your view. The detail available at 1:1 depends on the received video resolution. If you dismiss the window picker, the call continues and you can choose **Share window** again.

## Sketch together on a whiteboard

During a connected one-to-one voice or video call, choose **Whiteboard** and
invite the other person. Once they accept, both of you can draw, add arrows
and label the diagram. Undo removes your own last object. The board works with
the camera off and does not request screen-capture access.

Use Tab to focus the canvas and the arrow keys to move. Hold Shift for larger steps. Enter or Space starts and finishes a stroke or arrow, and Escape cancels it. For text, type a label, press Enter to focus the canvas, then position and place it. Open **Marks by author** and select a mark to locate it on the canvas.

Hide the board to return to the call and reopen it to continue drawing.
Use **Preview & export PNG** to preview a PNG and send it to the original direct
conversation. The attachment is a static image. **Save PNG** writes the
preview to your configured download folder, or the system Downloads folder,
and displays its path. Ending a call keeps the local sketch available to
export. Save or send it before starting or accepting another direct call,
discarding the sketch, locking the app or signing out. If a new call rings, choose **Save previous sketch** to save a PNG directly, then answer. Declining the call returns you to the sketch.

## Connection limits

WebRTC checks candidate paths independently of signaling. By default it uses
local host candidates, including reachable VPN interfaces. A site administrator
can provision STUN or TURN for one-to-one calls. TURN forwards encrypted media
packets while both endpoints remain online. An office carrying ordinary mail
may have no call route or media service.

For two isolated LANs, each client can use its local TURN service when the two
services can reach each other's advertised relay addresses and UDP allocation
ports. A link that allows only the federation TCP port cannot carry this media.
See [site call configuration](https://github.com/OctopusGarage/mesh-talk/blob/2694668ba15706dc0af37e04c351db2b8c4f6662/docs/network/post-office-federation.md#one-to-one-call-deployment).

If a call fails, use the microphone/camera check and **More → Connection**. See [Connect across networks](routed-networks.md) for topology limits.

## Further reference

[Settings and calls](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/settings.md)

[Network model](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network-design-reference.md)
