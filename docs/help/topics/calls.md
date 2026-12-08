# Experimental direct calls and LAN group voice meetings

Experimental calling is off by default. Enable it in settings to use direct voice and video calls or group voice meetings.

## Enable calling

1. Open **More → Settings → Notifications & calls**.
2. Enable the experimental calling option.
3. Open a direct conversation and use its call control.
4. Grant microphone or camera access when the operating system asks.

## Direct call history

After an answered call, open the direct conversation to see its direction, voice or video type, and duration. Timing begins when the peer connection connects. An accepted call that fails during setup shows a failure without a duration. If the application exits during a connected call, the saved entry can show an interruption with unknown duration. Each participating device records its own observation. Linked devices that support call history receive it through account history sync when enabled.

## Group voice meetings

Open an existing group with reachable devices on the same LAN. Start a voice
meeting from the group, or choose to join an available meeting. Each participant
needs experimental calling enabled and must choose to join before the app
requests microphone access. Invitations go to up to 64 known reachable group
devices when the meeting starts and expire after two minutes. A headphones
indicator beside the group name identifies an available invitation. Open that
group and choose **Join group voice**. On the initiating device, **Waiting for
others to join** means an invitation was sent. The other member still needs to
open the group and join. If no other group device is reachable, the app explains
this before opening the microphone.

Group voice currently supports up to four participating devices. Each device
sends its microphone audio directly to the other participants and plays their
audio locally. Group messages and post offices carry no meeting audio.
Existing group membership is required. A working group chat can coexist with
a blocked direct audio connection, for example on a Wi-Fi network that isolates
clients.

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

**Advanced diagnostics** is collapsed by default. With a device check running,
**Check local media connection** verifies advancing received audio samples or
decoded video frames through a same-app WebRTC connection. A track event alone
is not a passing result. This checks this computer's local media reception; it
does not establish another device's reachability, speaker output or call quality.
Permission, device availability and timeout failures include retry guidance.

## Availability and retry

If every known device is reachable only through a post office, clicking a call
control explains that no direct connection is available before requesting camera
or microphone access. **Check connection** opens the connection troubleshooting
view. A routed VPN connection can still be attempted; being on different LANs
does not by itself make a call unavailable. Older hosts with unknown route
information also remain attemptable. A known route is not a guarantee that media
will connect.

Capture, connection and unanswered/connection-timeout failures remain visible
until dismissed. **Retry** is offered for an outgoing call in the same signed-in
session and uses the latest discovered devices and routes. Technical details
are available separately from the explanation. Incoming-call failures can open
connection troubleshooting without creating an outgoing call automatically.

## Media playback and cleanup

Voice calls play the remote audio even when neither side has a camera. Video calls
fall back to audio capture if the camera cannot be opened; a remote stream without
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

Calling is experimental. A working message or post-office route does not guarantee a usable media path. Post offices are not a general media relay, and a cross-site introduction does not make the peers directly reachable.

Across LANs, both devices need a live direct signaling route and independently
reachable WebRTC host candidates, such as through a permitted routed VPN.
Calling currently configures no STUN/TURN servers and has no mailbox signaling
fallback, so ordinary NAT-separated networks are not guaranteed to work.

If a call fails, use the microphone/camera check and **More → Connection**. See [Connect across networks](routed-networks.md) for topology limits.

## Further reference

[Settings and calls](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/settings.md)

[Network model](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network-design-reference.md)
