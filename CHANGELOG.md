# Changelog

## 0.4.10

### Before you update

- Update both computers before linking them. The computer where you enter
  the code switches to the other computer's account.

### What's new

- Open More → Link a device → Mobile & web to pair a phone, tablet or
  browser on the same Wi-Fi. Keep the QR code window open until you
  confirm the connection.
- Flag messages in direct and group chats. Open Follow-ups beside search
  to return to a flagged message.
- Use Automatic file size limit to require approval for larger files and
  folders, even in chats where you receive files automatically.

### Improvements

- Eligible desktop installations now download updates in the background
  by default. Change this in More → About → Background updates.
- When you switch networks, the web app can retry through another post
  office if it was approved for the chat at send time and still is.
  Choose Retry on the original message to avoid sending a second copy.

### Known issues

- A full post office can discard its oldest copies before they expire.
  Devices that stay offline may miss those messages.

## 0.4.9.1

### Before you update

- If you use 0.4.9 or earlier, download and install this update manually.
  Older apps do not recognize four-part release tags. Your system installer
  may still show 0.4.9. Check About in Mesh-Talk for the full version.

### Fixes

- Click above or below a contact's name in Direct Messages to open the chat,
  even when there is no message preview. The avatar still opens the profile
  and the menu still opens conversation actions.

## 0.4.9

### What's new

- Start a temporary chat with an expiry time. You can rename it and invite
  more people. Older fixed pairs still have fixed membership.
- Send one file directly to a connected device. The recipient must accept.
  Direct transfers leave no chat history and cannot resume.
- Save files and folders in My drive (Preview). Back them up separately.
  Regular chat backups exclude drive files.
- Write Nearby posts offline (Experimental). Sharing starts off on each device.

### Improvements

- Voice and video calls are on by default. If you previously turned them off,
  the update keeps your choice.
- Attach files and folders with encryption on by default. Expand the transfer
  settings to change it for one send. A warning stays visible if you turn
  encryption off.

### Fixes

- Group chats retry brief history refresh conflicts in the background. If a
  refresh still fails, you can keep reading and typing without an error
  covering your messages.
- Direct chats show when this device last saw an offline contact, if known.
- Temporary chat titles stay consistent as people join or leave.
- Closing Drive or Nearby no longer opens a tooltip over the sidebar.

## 0.4.8

### Files and media

- For files and folders sent in direct messages, you can see which devices
  accepted or declined the transfer. A post office holding an attachment for
  an offline recipient is shown separately from confirmed delivery. Older
  clients may provide less detail.
- On the sending computer, locate the original file or folder from chat
  and history, or save a separate copy of the version you sent.
- If a saved file or folder is missing, you can save another copy from
  this device or retry the download when an authorized source remains.
- In group chats, a delayed history refresh no longer leaves a duplicate
  “Preparing file…” card after the sent attachment appears.
- Preview supported images and start playing supported videos while an
  accepted encrypted transfer is still downloading. You can still save the
  full file if a preview is unavailable.
- In direct and group chats, encryption stays on by default. You can choose
  unencrypted transfer for a single send. Use it only for public data because
  network observers and post offices may see contents and names inside folders.
  Message Yourself always uses encrypted transfer for files and folders.
- Upgrading now preserves access to older queued file cards without
  rewriting the outbox.

### Calls and chat

- Voice and video calls can connect across separate networks through
  configured post offices. Call connectivity depends on the available relay
  paths and device media support. Direct calls now appear in call history.
- The camera menu groups choosing a photo and taking one. Camera controls
  distinguish Desk View on supported Macs. Voice messages are next to Send.
- Improved post-office discovery across routed networks and recovery from
  stale desktop profile locks.

## 0.4.7

- During history sync, a channel invitation can now be accepted when its prerequisite
  arrives later in the same response.
- Sending messages no longer shows a notification permission banner. Notification
  settings now offer a direct route to system settings when permission is undecided.
- Protected messages and send-time expiry use icon buttons in the composer.
  Chat also keeps your reading position when you reverse the scroll direction as
  messages change size.
- On supported Macs, choose which window to share during a call with the system
  window picker. The desktop avatar gallery also supports browsing avatar packs.
- macOS installers and automatic updates now carry a signed application bundle
  with the same desktop identifier. If notifications were enabled for an older
  copy but replies are silent after updating, open notification settings in the
  app and check the system permission for the installed copy.

## 0.4.6

### Messaging and calls

- Group voice invitations now open the corresponding channel and respect call
  preferences and private message previews.
- Chat keeps your place as images load. Waiting images use a theme-aware
  placeholder, including when a media preview is concealed.
- Delivery receipts and group copy status recover more reliably after an
  interruption. Chat also preserves sticker artwork during sending.
- Country flag emoji render correctly on Windows.

## 0.4.5

### Added

- Install verified updates and restart directly on supported macOS, Windows NSIS
  and Linux AppImage installations, with manual installation retained for other
  packages. The first updater-enabled version still requires a manual install.

- Keep unfinished text drafts encrypted on this device and restore them after
  restarting, including protected-message drafts and their protection mode.
- Send protected text and images with concealed previews and controlled viewing;
  protected content stays out of Favorites.
- Catch up on group @mentions and choose how much recent text history to share with
  newly invited members.
- Edit and view account biographies and creation information, with private
  contact verification kept separate from public profile details.
- Collect messages and personal notes in Favorites, add descriptions, and keep
  eligible attachments independently of ordinary chat history.
- Back up and restore encrypted account data through local files, including
  Favorites and profile information. Google Drive backup is available in builds
  configured for it. Keep the recovery key separately; Google sign-in does not
  replace it.
- Let approved local agents read permitted conversation context and send messages
  through scoped access configured in Settings.
- Capture screenshots on supported Linux X11 desktops when the screenshot portal
  is unavailable, using the optional `xfce4-screenshooter` tool.

### Fixed

- Recover from transient node identity failures without requiring an app restart.
- Improve delayed-message recovery and unread navigation, account restoration,
  and chat responsiveness during profile changes and interrupted sends.

## [0.4.4](https://github.com/OctopusGarage/mesh-talk/compare/v0.4.3...v0.4.4) (2026-10-22)


### Features

* automate nightly updates and the version lifecycle ([#254](https://github.com/OctopusGarage/mesh-talk/issues/254)) ([105f8e3](https://github.com/OctopusGarage/mesh-talk/commit/105f8e3dcb76bf892e66f2f2da6b7a747f83f1bd))
* **chat:** show local delivery details for awaiting messages ([c233563](https://github.com/OctopusGarage/mesh-talk/commit/c233563e2b8bcf86cfe963a3ac6d26112778545b))
* **delivery:** expose bounded runtime attempt observations ([2ba0bec](https://github.com/OctopusGarage/mesh-talk/commit/2ba0becb9133f274ef722671f7ca678ada83e87b))
* improve exact search, delivery recovery and history costs ([6705bb1](https://github.com/OctopusGarage/mesh-talk/commit/6705bb19381e21440d0a17120f81131ecf916640))
* improve profile locking, delivery details, and search APIs ([12f6878](https://github.com/OctopusGarage/mesh-talk/commit/12f68788e5293d4e56f1ff78fddb77b17b211f59))
* **search:** add canonical recent-history references ([72f927d](https://github.com/OctopusGarage/mesh-talk/commit/72f927da4ba091c489fa2389546a53663a1cd016))
* **search:** expose owner-scoped bounded message context ([9f79c16](https://github.com/OctopusGarage/mesh-talk/commit/9f79c16cd343539e7ded56b5068e3392559773f7))


### Bug Fixes

* **auth:** streamline first-use account entry and saved login ([#261](https://github.com/OctopusGarage/mesh-talk/issues/261)) ([331adc9](https://github.com/OctopusGarage/mesh-talk/commit/331adc97541a808d80bf05d3bcc511ab27ae4567))
* **cli:** hold an OS lock for the node data directory ([70c8756](https://github.com/OctopusGarage/mesh-talk/commit/70c8756b31661e7af8c937a3ca15ca574997d881))
* **core:** retry profile publication and advance opaque relay pages ([d782c8d](https://github.com/OctopusGarage/mesh-talk/commit/d782c8de2b5179832714ae584c15edbff97cae30))
* keep chat responsive during sends and profile updates ([#259](https://github.com/OctopusGarage/mesh-talk/issues/259)) ([27dfd00](https://github.com/OctopusGarage/mesh-talk/commit/27dfd00228f61c838791f9bbca7be84ca1ca4e0c))
* **release:** bound legacy history at the verified source baseline ([#256](https://github.com/OctopusGarage/mesh-talk/issues/256)) ([c8de4f8](https://github.com/OctopusGarage/mesh-talk/commit/c8de4f8a1335c7846363a77861a9a46771ca588a))
* **validation:** align profile selectors with source evidence ([0dab724](https://github.com/OctopusGarage/mesh-talk/commit/0dab7243a6c7254fd352b58f212c4c66772ebe79))
* **validation:** include search consumers and delivery browser evidence ([8d40688](https://github.com/OctopusGarage/mesh-talk/commit/8d4068828938490ef3c1309908cdda2aa8b958ac))
* **validation:** require the delivery recovery portable scenario ([20358fc](https://github.com/OctopusGarage/mesh-talk/commit/20358fc8e7cd290f74545d177334e0b75e209965))
