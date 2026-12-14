# Send and receive files

Attach a file in a conversation and control whether incoming transfers require approval.

## Send a file

1. Open the intended direct conversation or channel. Expand the composer tools and choose the paperclip.
2. Leave **Encrypted transfer** selected for private material. Only conversation participants can read the contents. For public material, **Unencrypted transfer** allows network observers and post offices to read parts of the payload, which can include names inside a folder.
3. Choose **Attach a file** or **Attach a folder**. Confirming the system picker starts the transfer. The next picker defaults to encryption, even if you cancelled. Retrying the same attachment keeps its original mode.

The lightning icon marks a potential speed benefit for large public files.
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

Open **Message Yourself** to keep a file for yourself, even before another device is linked. In **Your devices**, choose whether linked devices synchronize history, file cards and attachment contents. Contents require an eligible trusted device that still retains them and is reachable. Synchronizing a card alone does not copy the file bytes.

## Recover channel attachments

A channel member can supply retained attachments when both devices have accepted membership, the required keys and a reachable authorized path, and the serving member permits **Share a copy**. Members and post offices retain bounded copies; an expired, deleted or evicted copy cannot supply missing bytes. A file card or historical copy count does not guarantee a source remains available. See [Channels](channels.md) for sharing and catch-up behavior.

## Control incoming transfers

Open **More → Settings → Files & downloads** to choose the default receiving policy. Individual conversations can override it through their attachment receiving settings. Review the conversation's policy when its behavior differs from the default.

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

Completed downloads provide **Reveal**. If writing the download fails,
check that the destination is writable, then use the file's retry action.

## Copy text from an image

In the macOS desktop app, click an ordinary image in the conversation to enlarge
it, then choose **Extract text** from the top-left button or the image menu.
Recognition uses the Mac's system Vision framework. Select the words you need in
the result panel and copy them, or choose **Copy all text**. Clipboard privacy
settings still apply. If recognition fails, choose **Retry**; a blank image shows
**No text found**. Closing the panel or preview releases its result.

Recognition requires macOS 10.15 or later and varies by image quality and supported
language. Large images are reduced before recognition. This action extracts text;
it does not reproduce the original document layout.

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

[File receiving settings](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/settings.md#receiving-and-saving-files)

## Choose photos and videos on Mac

Choose **Send a picture** in the message tools or **Choose photos and videos**
in the camera. On macOS 11 and later, grant Photos access to see up to 48
recent items per filter, newest capture first. Select photos and videos in
the order you want to send them. Numbers on the tiles show that order.
Click a thumbnail below to remove it, or **Send** to confirm.

For automatic syncing of iPhone photos, enable [iCloud Photos](https://support.apple.com/en-us/108782)
on the iPhone and Mac with the same Apple Account. Wait for new items to sync,
then reopen the picker. Recents reads the Mac library only. Continuity Camera
is for taking a new picture.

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
Mac Photos selection. They do not affect **From phone**.
Choose up to 24 files totaling 2 GiB or up to 12
selections with motion enabled. Protected messages accept one image up to
16 MiB. Only selected copies are staged for sending and retry.

## Choose from a phone

Choose **From phone** in the camera menu or the Mac Recents window with
nothing selected. This works independently of iCloud Photos. Pair over
Wi-Fi as described below. The computer needs a camera for the return code.
The phone page opens in library mode without asking for its camera or microphone.
If pairing fails because your browser restricts local connections, try
**Use phone camera** and then **Library**.

1. Check the chat name. Tap **Open library** and choose up to 12 items, or one photo for a protected message. The system picker controls browsing order. Tap a thumbnail to remove it.
2. Tap **Send** to submit in selection order. Alternatively, tap **Review on computer** to share just those thumbnails. On the computer, use arrows to reorder, remove unwanted items, then choose **Send**. **Return to phone** cancels review without sending.
3. Keep the page open. Choose more items or switch to the camera on the same connection. Disconnect to cancel remaining work. Already submitted items stay in the chat. After a disconnect check the conversation before pairing again and selecting any missing items.

Photos use JPEG by default. **Original JPEG/PNG** keeps the file provided by
the phone picker, including possible location data. HEIC and HEIF require
browser decoding and are converted to JPEG. Videos use the selected file
without re-encoding. MOV, MP4 and WebM require phone playback support.
HEVC playback also depends on the receiving device. Use the same per-item
limits as phone capture below.

## Use phone camera

Open the camera menu in a chat and choose **Use phone camera**. Both devices
need a reachable local network and cameras. Use a trusted phone and computer.
The phone needs internet access to load the HTTPS page from the project site.
Keep both codes private. Do not share screenshots of them.

1. Scan the computer code with your phone. Check that the address starts with `https://octopusgarage.github.io/mesh-talk/capture/`. Tap **Pair with computer** and allow camera access.
2. Show the return code on the phone to the computer camera within two minutes. Check the chat name on your phone. Keep that conversation open and unlocked.
3. Move around with the phone. Choose **Photo** or **Video**, then tap the shutter. Stop recording on the phone. You can also choose existing media.
4. Review, retake or tap **Send**. Wait for submission to the computer before taking another picture. Check the desktop conversation for delivery and retry. If disconnected during submission, check the chat before attempting another send.

The page uses your phone camera and microphone and sends only confirmed items
over an encrypted direct WebRTC connection. Captured photos are converted to JPEG
(up to 4096 pixels on the long edge and 16 MiB). Video requires supported
recording or playback formats and allows up to 60 seconds and 48 MiB.
Protected messages allow photos only. Switching chats, locking, signing out
or disconnecting ends the session. Pair again after ten minutes of inactivity.
Keep the page in the foreground. If pairing fails, check camera permissions,
Wi-Fi isolation and local network access. No relay is used.

On a Mac, the camera icon in the recent photo picker also opens Apple's
device import menu when available. Take a photo on a nearby iPhone and
confirm the imported photo on the Mac. For live webcam capture, use the
clock button to cycle between immediate capture, three seconds and ten
seconds. Tap the countdown to cancel. If an iPhone microphone cannot be
identified for webcam video, use phone capture instead.

## Take a photo

Open **Camera** in the message tools. Choose **Send a picture** for an existing picture or **Open camera** for a new one. Allow camera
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

Select the microphone beside **Send** to open **Voice message**. Select **Record** to request the microphone and begin a recording of up to 30 seconds. Stop to listen, record again if needed, or choose **Send voice message** to send it as an ordinary encrypted attachment. Cancelling discards the recording.

Receive and save the voice file the same way as any other attachment. Use **Reveal** to open its folder and play the file with a player that supports its format, including while offline.
