# Send and receive files

Use P2P file transfer in a direct chat or a group. To test a handoff on a LAN, send a small document, ask the recipient to open it and reply in the conversation. A file card can arrive before the bytes do.

## Send a file

1. Open the intended direct conversation or channel. Expand the composer tools and choose the paperclip.
2. Keep **Standard · Encrypted** for private material. To change the settings for this send, expand that row. Choosing **Unencrypted** allows network observers and post offices to read parts of the payload, which can include names inside a folder. Standard transfers to yourself always use encryption.
3. Choose **Attach a file** or **Attach a folder**. Confirming the system picker starts the transfer. The next picker defaults to encryption, even if you cancelled. Retrying the same attachment keeps its original mode.

When you retry a pasted file or send a staged capture, check the protection
and expiry shown next to its name. If they differ from the current composer
settings, confirm the listed settings before sending. To use different settings,
remove the item and paste or capture it again with the settings you want.

Turning off encryption can speed up standard transfers of public files.
In a direct loopback test on one Apple M2 Mac, a 16 MiB file took 3.21 seconds
encrypted and 0.95 seconds unencrypted. A 64 MiB file took 12.80 and 2.60
seconds respectively. These medians cover four transfers per mode and size
from send through verified save. Devices, network limits and relay paths
can change the result. Keep encryption on for private material.

Both modes verify integrity and require a compatible recipient with receiving permission.
A file card can appear in history before the contents are available locally.

Choose the camera or media picker to send photos and videos in chat.
Supported photos up to 16 MiB appear automatically. By default, encrypted
chat videos up to 50 MiB arrive without approval. Click the preview to play,
even when no cover image appears. Use the paperclip to send the same photo
or video as a file instead.

Chat photos and videos stay encrypted with your local chat history. Saving a
copy to another folder lets you use it outside the app. Moving or deleting
that copy leaves your chat media intact. In the conversation list, photos
and videos show a short label. Paperclip attachments show their filenames.

Larger photos and videos follow the file receiving policy.
Once accepted, a video may play while the download continues. Items beyond the
media transfer limit appear as files. If playback fails, retry or save the completed
video and open it in your player.

Reachable devices can transfer files directly on a local network. A post office
is optional and can keep a copy for later pickup. An interrupted download can
resume when a permitted source still has the missing data.

The file card shows the transfer mode and the deadline for short post-office
custody when it has the original offer. Attachments above 64 MiB normally have
three days of post-office custody, shortened by any earlier message expiry.
A past deadline can still leave the sender or another authorized source
available. Older relays and already stored legacy copies can follow their
original policies. A body-custody confirmation records a previous relay
acknowledgment.
Group cards can also show when custody is pending for recipients.
A recent relay reply can report insufficient space, missing short-custody
support, or an unspecified plaintext rejection. An alternate source may
remain available while this notice is visible.

On a sent direct file or folder, expand **Recipient devices** to see the
latest results known to this sender. If one device declines and another
accepts, check the individual rows. **Accepted** allows the download.
**Received** confirms the complete payload on that device. It does not show
whether someone opened it or saved a separate copy. **Last checked** is when
this client read the status. An offline device may have changed since then.

On a sent group attachment, expand **Member device receipts** to check
reachable group devices and see their latest signed receipts. Compatible
devices show download progress while they report it. **Received** means the
device has verified the complete attachment. An offline device can still show
its most recent signed receipt.

## Send directly to one device

In a private chat choose the paperclip, expand **Standard · Encrypted**, then select **Direct**. In **Message Yourself**, use **Send to my device now** for a one-time transfer. If it is unavailable, check the connection or choose
**Standard transfer**. Groups only support standard transfers.

One available device needs no selection. With several devices, the first to accept receives the file. You can also select a specific device. Choose **Unencrypted** only for public files on trusted networks. Under **Advanced options**, you can turn on **Verify file integrity with SHA-256**. This checkbox
starts off each time. Select **Choose a file to send…** and pick one file. The
recipient has two minutes to select **Save as** and choose a new filename.
Both devices need a compatible version and a direct connection.

Encryption starts on for each send. If the other device does not support
encrypted direct transfers, update it or send an ordinary encrypted attachment.
Choosing plaintext lets anyone on the network path read the file. Without
SHA-256, changes to plaintext may go undetected. A direct connection can use
a routed LAN or VPN. Sending to yourself requires another linked device and
approval there.

The transfer panel shows progress, speed and estimated time remaining as
data arrives. The panel lasts for the current session. Direct
transfers cannot be retrieved from chat history, resumed, forwarded by a post
office or downloaded on other devices. If interrupted, send the file again.

## Find a file you sent

On the computer you sent from, click the folder icon on a file card to
select the original file or folder in your file manager. Right-click the
card to copy its path or choose **Save sent copy as…** to export the version
you sent, if still available. Editing the original does not change that copy.

Other computers do not receive your path. Older messages, pasted items and
attachments whose originals are missing may offer only the saved copy or a
save action. If the original moved, Mesh Talk does not search for another
file with the same name.

## Recover a missing download

Click **Reveal** on the file or folder. If the saved item is gone, choose
**Get another copy**. If this device still has the contents, choose a new
destination. Otherwise, an accepted transfer can resume from an authorized
source. When the contents are ready, choose **Save**. A sender, sharing
member or post office may have already discarded its copy. Reconnect a
detached drive before retrying if the original download is still on it.

## Attach a folder

Choose **Attach a folder** from the composer tools. Encrypted transfer is the default. Where available, unencrypted transfer can be faster for large folders. Use it only for public data because network observers and post offices may see contents and file names. The receiving policy applies to the specific offer. Seeing the folder card in a conversation does not establish that its contents have finished downloading.

Ordinary files and packed folders can be up to 118 GiB each. Use **Attach a
file** or **Attach a folder** for large items. Transfers above the legacy
inventory size in encrypted mode (about 9.16 GiB) need compatible endpoints.
For items above 64 GiB, update both endpoints first. If disk space runs low
during reception, the attachment shows the saved percentage and how much
space to free on this device. An accepted download retries automatically
when space and a source are available. For a pending offer, free space and
choose **Receive**. If saving the completed item fails, free space on the
destination or choose another location.
Allow space for retained transfer data as well as the download. Saving a folder temporarily
requires space for both its archive and extracted contents. A post office uses its
own custody quota. Use a reachable compatible peer for files beyond that quota.

## Read a QR code in an image

Open an ordinary chat image and choose **Recognize QR code** from its image actions. Review the decoded text. A recognized web address offers a separate action to open it; scanning the image alone does not visit the address.

## Keep files across your devices

In **Your devices**, enable attachment sync on both devices to share content.
In **Settings → Files & downloads**, choose the size limit
for automatic downloads on this device. **Never** keeps cards available for
manual download. Expand **Download to this device** on a missing file to
choose a method, or schedule an encrypted download when the source returns.
Both direct modes verify the saved file against the original card. Plaintext
exposes the contents on the network. A direct connection alone does not prove
that the other device still has this file.

Open **Message Yourself** to keep a file for yourself, even before another device is linked. In **Your devices**, choose whether linked devices synchronize history, file cards and attachment contents. Contents require an eligible trusted device that still retains them and is reachable. Synchronizing a card alone does not copy the file bytes.

## Recover channel attachments

A channel member can supply retained attachments when both devices have accepted membership, the required keys and a reachable authorized path, and the serving member permits **Share a copy**. Members and post offices retain bounded copies; an expired, deleted or evicted copy cannot supply missing bytes. A file card or historical copy count does not guarantee a source remains available. See [Channels](channels.md) for sharing and catch-up behavior.

## Control incoming transfers

Open **More → Settings → Files & downloads** to choose the default on this
device. Use **Automatic file size limit** to require approval for larger files
and folders, even in chats where you receive files automatically.

In a private chat or group, open **More → Receive files**. A private chat
choice applies only there. A group choice applies to files you receive from
all its members. Choose **Use global setting** to reset the conversation.
After an upgrade, groups using the global setting still ask for senders you
previously set to ask. Select **Receive automatically** in a specific group
to allow files from all its members within your size limit. Changing the
setting preserves files already saved and your decisions on individual offers.

In **Files & downloads**, turn off **Automatically receive chat videos up to
50 MiB** to review incoming clips. A conversation set to ask also requires
approval. **Clear cached previews** releases unused previews on this device
without deleting messages, originals or saved files.

Receiving approval and the [download folder](download-location.md) are independent. Choosing a folder does not grant permission to receive a transfer.

After an attachment is accepted, Mesh Talk waits for its complete contents and
automatically saves it in the configured download folder, or the system Downloads
folder when no folder is configured. You do not need to press **Save** after
receiving it. Chat media stays in the app until you choose to save it.

## Find received files

Use **Received files** in the sidebar to browse locally known file entries. If a transfer is waiting, check consent and connectivity before looking for a completed file on disk.

With several entries, search by file or sender and filter by **Pending approval**,
**Failed** or **Saved**. **Clear** removes both the query and the filter.
For an accepted attachment still arriving, **Stop receiving** changes the
receiving decision to declined. Choose **Receive** to allow it again. Dismissing
the entry only hides it from the list.

Completed downloads provide **Reveal**. If writing the download fails,
check that the destination is writable, then use the file's retry action.

## Copy text from an image

On macOS, open an ordinary chat image and drag across the words you want.
Press **Command-C** or right-click the selection to copy. **Highlight recognized text** in
the toolbar highlights recognized areas. Right-click the image and choose
**Copy all text** to copy every recognized line. Press **Escape** to clear a
selection. When zoomed in, drag outside text or hold **Space** to pan.

Apple Vision analyzes the open image locally. Use **Review text** (⌘⇧E) to
correct recognition errors or select with Shift and the arrow keys, then press
**⌘C**. **Copy reviewed text** includes corrections. **Copy all text** keeps the
original transcript. Corrections stay in memory until you close the image.
Selecting directly on the image still copies the recognized words. Press **Escape** to
return to the image. **More actions** or **Shift+F10** opens the image menu.
If recognition fails or finds no text, choose **Retry**. Large images are reduced for recognition. Accuracy and reading
order vary with image quality, language and layout. Clipboard privacy settings
apply. Closing the preview discards the result. Protected images are excluded.

## Image actions

Right-click an enlarged ordinary image to open the app's image menu:

- **Copy image** copies the whole decoded image as PNG, independent of zoom or pan. This action appears when the platform provides image clipboard support. If the clipboard refuses access, the app reports the failure; use **Save as…** instead.
- **Save as…** uses the app's file-saving dialog. Cancelling creates no saved file.
- **Reveal** appears after saving and opens the file's location.
- **Share image…** appears only when the platform reports file-sharing support.

The browser's new-window/download commands and automatic **Copy Subject** action
are not exposed. Copying a subject would remove its background; it is different
from copying the whole image and is not currently integrated.

Copied images and text follow your copy-confirmation and clipboard-clearing settings in
**Privacy & security**. Clipboard clearing is best-effort: if read access is denied
or the system has changed the PNG representation, the app leaves the clipboard
untouched rather than overwriting unknown content. Protected images do not allow text selection or copying.
Press **Escape** or use the close button to return to the conversation.

## Further reference

[File receiving settings](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/settings.md#receiving-and-saving-files)

## Choose photos and videos on Mac

Select **Choose photos and videos** from the camera menu or the camera preview
to open the system file dialog. It filters for supported media and does not
request access to Photos. To send a picture or video stored only on your
iPhone or iPad, AirDrop it to your Mac first. No iCloud Photos sync is required.

To browse recent captures on macOS 11 or later, select **Photo Library…**
from the camera menu. Grant access to the Mac Photos library to see up to 48
recent items per filter, newest capture first. Select photos and videos in
the order you want to send them. Numbers on the tiles show that order.
Click a thumbnail below to remove it, or **Send** to confirm.

With nothing selected, use **Photo Library…** on macOS 13 or later to browse
older items, download cloud-only previews or choose individual items without
granting library access. The system controls the order in this view. **Files…**
opens the local file dialog. Older Macs and other desktop platforms use
the local file dialog directly.

In **Format & Live Photos** (sliders icon), both options start off.
Turn on conversion to export HEIC or HEIF as JPEG and videos as MP4.
Conversion may change quality and metadata. A Live Photo normally sends as
a still. Choose to send both parts to add a separate video. Protected messages
show **Photo format** with only JPEG conversion. These settings apply to the
Mac Photos selection.
Choose up to 24 files totaling 2 GiB or up to 12
selections with motion enabled. Protected messages accept one image up to
16 MiB. Only selected copies are staged for sending and retry.

## Take a photo

Select **Camera** → **Open camera** in the message tools. Allow camera
access when prompted. When multiple cameras are available, hover over an icon above the preview or
focus it with the keyboard to see the full device name and purpose. Select the
laptop for the built-in camera, the scan frame for a top-down Desk View, or the
camera for a standard view. A recognized iPhone has a phone icon.
Take a photo, then choose **Retake** or **Use photo**. The confirmed photo joins
pending attachments; add text if needed, then press **Send**.

Taking a photo does not use the microphone. The camera stops after capture or
when you close the dialog, leave the conversation, or lock/sign out of the app.
The live self-camera preview may be mirrored; the saved photo preserves the
camera's original orientation so text remains readable. Photos are captured as
JPEG with a maximum long edge of 1920 pixels.

If access is denied, allow camera access in your operating system's privacy
settings and retry. If the camera is unavailable or busy, close other apps using
it and retry, or choose an existing photo instead.

## Record a video

Choose **Camera** → **Open camera** → **Video**. Select a camera and start
recording. Allow microphone access when prompted. The timer shows elapsed
and remaining time. Choose **Stop** or let recording stop at 60 seconds.

Play the clip back with sound. Choose **Retake** to discard it or **Use video**
to add it to the composer. Choose **Send** to send the attachment. Any text
draft stays in the composer for a separate message.

Recordings use MP4 or WebM depending on device support. If the clip exceeds
48 MiB, record a shorter one. If recording is unavailable, attach an existing
video as a file. Protected image messages only offer photo capture.

## Send a voice message

Select the microphone beside **Send** to start recording in the composer. Your text draft stays in place. Choose **Stop recording**. Listen or record again if needed, then select **Send**. Recording stops at 60 seconds without sending. After recording again, listen to either take and choose which to keep. Escape stops playback without choosing. If a replacement recording fails, the previous take remains available. Use **Discard** to remove a reviewed take. Switching chats stops recording and keeps the take for review without sending it. Completed takes stay in their original chats for up to four conversations while the chat session remains open. They are not saved across restarts or sign-out.

On a Mac, start recording directly. Choose **Transcribe this take** during
recording to transcribe the entire take after stopping, or **Transcribe recording**
afterward. Neither action changes the default. In **Settings → General**, set
**Automatically transcribe recordings** and **Recognition language** independently.
Automatic transcription shows interim words during capture. Stopping transcription
keeps the recording. Changing languages mid-recording uses the whole take after
stopping. For a completed take, select a language and choose **Transcribe again**.
An unchanged transcript is replaced in place. After editing, choose whether to
insert the new words at the cursor or cancel. The recording's language choice
does not change the default.

Change **Hold to talk** in **Settings → Shortcuts**. With the message box focused,
hold Command-Shift-M and release to review. Recognition requires microphone
and speech recognition access and on-device support for the selected language.
If recognition is unavailable, you can still send the recording. Retry uses
the same take without opening the microphone again.

If a language shows **Needs setup**, stop recording and open **System Settings →
Keyboard → Dictation**. Check that the language is selected. If macOS says
support will download later, the language is already selected but local
recognition may still be unavailable. For denied access,
use **Privacy & Security → Microphone** or **Speech Recognition**. Return to
Mesh Talk to check again, or choose **Check again** after downloads finish.
If you requested transcription and the same recording is still open, Mesh Talk
can retry it when recognition becomes available. This never sends a message.
After changing microphone access, start recording yourself.

Review the final words in the normal message box. **Enter** sends text only.
To send just the recording, leave **Include text** unchecked. For M4A and WebM,
check **Include text** to review the transcript or type your own words even
while language support is downloading. Edit the attached text separately from
the message box. Send once for one message. Recipients can read the text below
the player once the recording arrives, without playing it. Older clients may
show only audio. The text travels with the original file when saved or forwarded.

Removing the audio keeps the
text. Clear the audio preview before recording another passage. Final text follows
the usual draft and translation settings. Online automatic preview sends that
text to the selected provider. Interim words never trigger translation.

Voice messages arrive automatically and stay silent until you select the bubble. Its width and seconds indicate the length. Select it again to pause or resume. Starting another message stops the first. During playback of messages at least 10 seconds long, select the speed to cycle between 1×, 1.5× and 2×. A dot indicates incoming audio not yet played in this session. The indicator can reset after restarting or clearing recent playback history. The conversation list shows a voice label. Older voice attachments may still require file approval, as do ordinary audio files under your file settings.
