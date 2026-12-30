# Settings

Settings opens on **App behavior**. Only the selected category mounts its page.
Hovering over or focusing a category can preload its code without starting its
editors. Scrolling never changes the selected category.
A page load failure offers Retry without closing Settings. Routine
changes save automatically after the backend acknowledges them. The status line
shows saving and successful completion; failures appear with the affected
category. If a write succeeds but reloading its canonical value fails, reload
settings to confirm the value before editing it again.

Installation startup and account sign-in load their respective native settings files. A missing file uses defaults. Unreadable or invalid settings stop that activation and preserve the original file for recovery. Older documents retain their values and receive defaults for omitted fields.

## Appearance feedback

Language and personal theme choices can finish loading after Settings closes.
Cancel a pending language switch or choose another language to supersede it.
A local save confirmation refers to this account on this device. Linked-device
synchronization may still be pending. Retry a failed save beside the choice.
Chat layout confirms message position, spacing and text size independently.

## Workspace navigation

Use **Settings → Appearance & language → Navigation bar** or the bar's
ellipsis menu. Right-clicking the bar also opens the menu. The bottom
chevrons switch between icons and labels and icons only. Hiding the bar
leaves a menu button with the unread count at the upper left. Choose a page
there or pin the bar again. Escape dismisses the menu first.
Command+Shift+B on macOS and Ctrl+Shift+B on Windows and Linux toggle visibility.

Automatic mode uses labels on touch-first devices. With a fine pointer it
uses icons below 1280 CSS pixels and, by default, in split view. Turning
off the split-view preference leaves the normal width rule in effect.
An explicit mode wins over these rules. Reset restores automatic mode and
compact split navigation. Each local account stores its explicit choices on
this device. Resizing and opening a page never write a preference.
If saving takes longer than 15 seconds, **Reload** reads the currently saved
layout. The pending write can still complete. Layout editing resumes when
the device confirms or rejects that write.
Use the list button or Command+B / Ctrl+B outside editors to toggle the
conversation list independently. A chat pane narrower than 620 CSS pixels
offers a temporary list. Escape, choosing a different conversation or
clicking elsewhere in the shell dismisses it. Widening restores the saved
choice. Focus mode temporarily hides the rail, conversation list and split
view. Use the same button to restore the layout.

On macOS, the app name sits beside the native window controls. With the
conversation list open, the list and focus buttons share the row above search
with Notes, temporary chat and channel creation. Collapsing the list moves the
layout buttons into the title bar. Exit focus mode to restore the previous
layout, including the saved list choice. Forum, Moments, My drive and
Favorites share the same title row and focus button position.

Chat stays first. In Appearance, use the arrows to reorder enabled shortcuts
and the switches to move items to the navigation menu. Disabling a feature
removes it from both places without changing its position. Reset restores
all shortcuts in their default order and expands the list. The conversation
list width remains independent.

## Personal chat in the sidebar

Message Yourself starts expanded. Use the double chevron on its row to
collapse it. The bookmark beside Direct messages opens the same conversation
without expanding the row. Use the adjacent double chevron to restore the row.
The native profile stores this choice per local account on this device,
independently of the temporary Direct messages disclosure. Failed writes leave
the last saved layout in place. Opening a conversation never changes this setting.

## Categories

Categories follow three navigation groups. Narrow windows retain the same order in
an accessible horizontal navigation strip.

| Group                   | Category              | Controls                                                                                                      |
| ----------------------- | --------------------- | ------------------------------------------------------------------------------------------------------------- |
| Experience              | App behavior          | Launch at OS login, close-to-tray behavior and Early access.                                                                |
| Experience              | Appearance & language | Display language, themes, wallpapers, desktop icon and chat layout.                                          |
| Experience              | Notifications & calls | Notifications, message previews, calling, ringtone and microphone/camera checks.                 |
| Experience              | Shortcuts             | Screenshot bindings, opt-in global registration, registration status and reset.                               |
| Privacy & data          | Privacy & security    | Privacy preset, lock/sign-in, clipboard protection, hidden contacts and related permission summaries.         |
| Privacy & data          | Permissions           | [System access](../operations/platform-permissions.md#device-permissions), remote input, notification authorization and the shared launch-at-login switch. |
| Privacy & data          | Files & downloads     | Attachment receiving defaults and download destination; conversation-specific overrides remain available.     |
| Privacy & data          | History & backup      | Local retention, encrypted backup, last-backup metadata and restore guidance.                                 |
| Connection & extensions | Discovery & connections | Visibility, reply permissions, device discovery and routed networks. |
| Connection & extensions | Messaging & delivery | Post offices and help received from other group members. |
| Connection & extensions | Network assistance | Group history, cached attachments and call forwarding offered by this device. |
| Connection & extensions | Agent access          | Scoped local agent access, allowed conversations, grant duration, activity and setup instructions.            |

Privacy has separate preset, locking/sign-in and clipboard sections. Notification
previews and agent grants retain one authoritative editing page, with read-only
summaries and links from privacy. Network controls distinguish device discovery,
cross-network discovery and offline delivery; dependencies and saved preferences
retain their existing behavior.

Search matches translated category, control and subitem labels in the current
language. It reads no saved values and mounts no additional pages. Select a result
with a click or the arrow keys and Enter. Escape clears a search before closing
the dialog. Advanced delivery controls expand on navigation. Options that
require calls first lead to the call switch when calls are disabled.
Search never changes a permission.

Direct calls and group voice share one account preference. New accounts and
records without the field default to on. Preserve saved values on upgrade,
including off values written by older versions. The renderer keeps calling
disabled until it loads the active account. Media capture, group voice
forwarding and meeting admission retain their separate controls.

Internal category IDs and stored preference keys remain stable.
`settings/model.ts` owns groups, order, labels and control-to-category routes.
Moved control links resolve through that mapping, including language, screenshots
and agent access. Save/error feedback belongs to the page that contains the editor.

## Early access

**App behavior → Early access** lists features by their translated names and
explains where to use them. Search by name, alias or stage to focus the matching
entry without opening the feature or changing permissions. Switches show the
current account's choices on this installation. The desktop account settings
writer persists them independently of linked-device preferences and WebView data.
Nearby posts, Moments, status and Drive start enabled. Remote viewing starts off
and still requires calls and separate authorization when enabled.

Turning a feature off closes its views and blocks new access on this device.
Confirm before losing unsaved edits. Saved content, existing copies on other
devices and already delivered status updates are retained. Drive also pauses
inbound shares. Turning it back on or restoring defaults keeps the pause until
the owner explicitly resumes sharing. Ordinary chat attachments remain available.
Turning off Nearby posts or Moments preserves the previous publishing scope
for the next activation.

- **Experimental** means the interaction or underlying policy may change
  substantially or be removed. Nearby posts is available locally, with sharing
  off per device.
- **Preview** means the intended workflow is usable while reliability and
  compatibility are being validated. My drive is available from the sidebar.
  [Back up its files separately](mesh-drive.md#encrypted-backup-and-recovery).
- **Stable** features have no badge. Age alone does not determine maturity.
  A permission, a power-user setting or a default-off policy alone does not
  justify an experimental label.

### Maintaining the catalog

Register a distinct user-facing feature in
[featureStages.ts](../../frontend/src/features/chat/featureStages.ts) only when
its stage helps someone decide whether to try it. Use the same small stage icon in the
catalog and in the feature dialog title for sidebar shortcuts. A flask marks experimental features and
an eye marks previews. Reveal the name and explanation on hover or keyboard
focus. Keep explanations visible in the catalog on touch devices.
Use a small upper-right stage badge on sidebar shortcuts without shifting
the primary icon or label.
Keep implementation details and individual actions under their parent.
For choices such as expiry and recall, explain the actual consequences.
Include localized guidance, the actual initial availability and the owning guide's acceptance criteria. Catalog metadata is static.
Rendering it must never initialize a service or change permissions. Apply
explicit changes through the native settings writer and recheck feature access
alongside the owning service's permission checks. Prefer an available
entry point when exploration is reversible. Require an explicit decision before
disclosure, remote access or ongoing resource use.

Review entries during release preparation. For Nearby posts, verify offline
edits, scope changes and withdrawal on reconnect. For My drive, verify backup
and restore on supported platforms, including recovery with unavailable
storage nodes. Promote when the workflow is settled and its failure and recovery tests pass on supported
platforms. Remove the catalog entry and badge together, preserving settings.
Before retiring a feature, stop new work, explain how users can export existing
content or revoke grants, and test upgrades with saved data. Record the decision
in the [decision log](../decisions.md).

## Linked-account scope

With preference synchronization enabled, linked devices share portable settings:
notifications and preview preference, calling and ringtone, post-office
master/send/receive, LAN restriction, bridge discovery/hub, privacy preset, idle and
hidden locking, sensitive-copy confirmation and clipboard clearing. Existing
appearance preferences include language, theme, wallpaper and library selection.
Custom themes, stickers, avatars and their validated assets use versioned private
account documents. Contact remarks, pins and private contact/group photos share
account scope; they do not change a contact's public signed nickname.

Message alert sounds, per-conversation send timers, local history retention,
download destinations, autostart, close-to-tray,
stay-signed-in, update channel, OS authorization, local-agent grants, screenshot
shortcuts and device sync selection remain local. [Chat layout](../help/topics/appearance.md#adjust-chat-layout)
uses the native profile on this device for message side, spacing and text size.

Imported linked-device preferences may strengthen local privacy protections,
but do not silently weaken them. Weaker imported preview, lock, clipboard
or copy-confirmation values retain the current local protection;
mixed settings show Custom. An explicit local change can apply the weaker value
after [identity verification](privacy-controls.md#verify-sensitive-operations).
Invisible mode and reply-permission grants remain device-local under
[privacy controls](privacy-controls.md). Attachment acceptance is a decision by
the receiving device, and TOFU/manual safety verification remains installation-
local; neither is expanded by importing another device’s settings.
Enabling a shared notification preference never grants OS permission implicitly.
Local encrypted-storage keys and device identity also remain distinct.

The explicit kept-source pairing action seeds missing portable preferences and
legacy libraries, drafts and private photos. Storage performs create-only seeding
atomically, preserving existing values and tombstones. Fresh joining-device defaults
cannot overwrite established account choices. Each preference key has an independent
version; changes overlay the current canonical settings instead of replacing an
outdated whole-device snapshot. Backup does not export device-local settings;
see [backup and recovery](backup-recovery.md).

## Local agent access

The conversation selector shows selected conversations out of the listed total.
The separate scope hint states the authorization limit of 16 conversations.

In **Agent access**, expand **Allowed conversations** to choose the contacts or joined
groups a local agent may send to, then enable **Local agent access**. The collapsed
picker shows the selected count out of the listed total. Search contacts and groups or use
**Selected only** to review and remove grants, including unavailable conversations.
The list scrolls within a bounded area so large rosters do not grow the settings
page. Search and filters never change saved permissions. Selecting or removing a
conversation saves immediately; removing the final selection disables access.

Privacy & security also shows the agent's acknowledged status and selected
conversation count, with a link to this editor. Enabling access or expanding its
scope requires [fresh identity verification](privacy-controls.md#verify-sensitive-operations).
Disabling access and removing selected conversations remain available without
an additional verification prompt.

New authorizations default to **One hour**. **Until I turn it off** is an explicit
choice; existing continuous authorizations remain continuous. The page shows
the saved deadline and an expired state. **Renew authorization** requires identity
verification; refreshing status, retrying a failed service, editing the selected
conversations and restarting do not renew authorization. Recent activity shows
content-free accepted/retried sends from the local agent interface; it does not
identify a particular AI application or prove recipient delivery.

The switch starts the desktop's existing
integration service with a loopback HTTP adapter. No CLI or additional download
is needed. Agents can send text and replies; they cannot read chat history.

**Copy instructions** is available directly under **Connect your agent** after
access is enabled. **View agent instructions** expands the same short bootstrap
containing the live API help URL and the managed-file explanation. Technical
paths remain inside this disclosure. Enabling also maintains a single
Mesh-Talk block in the displayed Codex user-level `AGENTS.md`. Disabling stops
admission, removes the scoped credential and removes only that block, preserving
other instructions. Saved choices belong to the signed-in account on this device.
Running, disabled and unavailable states are reported separately, with retry for
failures. The app must remain running and unlocked; normal login restores enabled
access and updates the bootstrap to its new endpoint. See the
[local API guide](bot-integrations.md#desktop-local-agent-access) for discovery,
authority, credential handling and transport limits.

## Ringtone preview

**Notifications & calls** plays one ringtone preview per view. Starting another
preview stops the previous one. Closing Settings, switching accounts or disabling
calls stops playback and discards any preview queued by an unfinished preference
save.

## Microphone and camera check

The **Notifications & calls** page contains inline device checks when calling is
enabled. Explicit microphone/camera actions are independent; no media is acquired
by opening Settings. Preview and input feedback remain active only until stopped
or their view/session retires. Active calls and device checks do not compete for
capture. The More menu does not expose a separate development self-test.

The library runner owns bounded capture, enumeration and advanced negotiation,
connection and receive-statistics waits. Abort or timeout disposes late streams,
peers and owned playback. The panel owns microphone analysis and muted local
camera preview. Advanced diagnostics require actual received-media statistics,
remain collapsed by default and make no remote-connectivity claim. See
[calling help](../help/topics/calls.md#check-microphone-and-camera).

## Screenshot shortcuts

**Shortcuts** provides separate bindings for **Capture screen** and **Hide window &
capture**. Click a binding and press a modifier with a letter, digit or F1–F12;
Esc cancels recording without closing Settings. Clear removes one binding.
**Restore defaults** restores both bindings while preserving the global switch.
The defaults are Ctrl+Shift+X and Ctrl+Alt+Shift+X on Windows/Linux, and
Command+Shift+X and Command+Option+Shift+X on macOS. Editing/system reservations
and duplicate bindings are rejected. Shortcuts save with the signed-in local
user's device preferences, survive restart, and never propagate to linked devices.

**Use screenshot shortcuts globally** is off by default. Application shortcuts
work while Mesh-Talk is focused, including from the composer. Opting in uses the
same bindings while another application is active or Mesh-Talk is in the tray.
The app must be running, signed in and unlocked. Linux global registration
requires a native X11 session; Wayland retains application shortcuts. The X11
listener starts with the first registered global binding and retires when the
last binding is released, including on lock, logout or disabling global capture.
Native OS registration failures are reported with Retry; a failed replacement preserves
the previous saved bindings and restores registrations where the OS permits.
Unexpected rollback failures report degraded global availability instead of
claiming that a partially restored set is active.

Background activation acquires the screen before showing the editor. It uses
the existing capture backend and display selection; it does not change the
platform's screen-recording permissions. With no writable conversation selected,
the shortcut only shows Mesh-Talk and asks the user to choose a conversation.
An open modal, shortcut recorder, active capture or editor blocks another capture.
IME composition and held-key repetition never launch capture. Screenshots retain
their originating conversation and enter the existing pending-attachment flow;
only Send/Enter from that flow hands them to delivery.

Composer tooltips show the acknowledged binding and effective scope (App only or
Global). The editor's floating controls expose their actual shortcuts, including
native modifier labels and accessible `aria-keyshortcuts`. See the
[screenshot guide](../help/topics/screenshots.md) for editor keys.

`src-tauri/src/screenshot_shortcuts.rs` owns canonical validation, transactional OS
registration, native session/lock checks and registration tokens. Renderer
cleanup cannot suspend a newer registration. Runtime replacement, locking and
logout retire listeners and registrations; capture checks session and lock
revision again before releasing pixels or restoring a window. The frontend
`screenshot/useScreenshotShortcuts.ts` connects this owner to attachment intake,
and `shortcutRouter.ts` admits at most one acquisition independently of native
event-listener setup. The ordinary settings controller owns acknowledged edits;
a successful shortcut write updates routing even if full-settings readback fails.

Focused native and frontend tests cover validation, rollback, local persistence,
event routing, stale generations, delayed cleanup, modal/input ownership and
save/readback failures. Browser scenarios exercise settings at 1440×1000 and
760×520, customization, hints and synthetic global events. Browser mocks do not
prove OS accelerator delivery, tray wakeup, permission dialogs or native window
restoration. Those remain packaged native acceptance boundaries on each platform.

## System notification permission

A successful background notification submission can also request one local
message sound. The main window receives only a mention flag after the existing
notification policy accepts the alert. New account documents use Mesh Original
and Relay. Older documents without a profile keep Classic and their saved tone.
The native account settings writer owns the profile and optional send and save
switches on this device. Switching profiles leaves the shared ringtone alone.
Foreground action sounds use the active chat owner, require notifications and
message sound, and stay silent during calls. Only confirmed local admission
triggers send feedback. A cancelled save or an unconfirmed result stays silent. The app plays this through its audio
output, so OS banner delivery and Focus behavior can differ. The independent
sound switch never changes call ringtones or preview privacy. Bursts within
1.2 seconds share an alert. The account stores at most one imported clip on
this device. [Notification settings](../help/topics/notifications.md) lists limits.

The notification switch saves the signed-in account's shared preference;
it does not override operating-system authorization. While enabled, its row shows
current system permission separately. Turning the switch on checks permission and
requests access only when the OS has not recorded a decision. Existing denials
show **Open system settings**. Expand **More options** for manual instructions
and **Check again**. If opening settings fails, instructions appear immediately.
On macOS, **Settings → Permissions** also includes notifications in the review.
Skipping a step moves focus without requesting access.

Permission is observed when notifications are enabled, when opening their settings
page and on window focus/visibility restoration while that page is open. Concurrent observations share pending work but settled results are never
used as permanent authorization. Startup and passive observations do not prompt.
Closing the originating view or replacing its account invalidates a request that
has not yet reached native prompting; a system dialog already started cannot be
recalled by closing the view.

Sending messages never checks notification permission or shows authorization guidance.
On macOS, undecided authorization offers both a native request and system settings.
If permissions appear enabled for another copy, quit and reopen the installed app from Applications.

macOS uses the installed application's `UNUserNotificationCenter` for permission
observation, explicit authorization and delivery. All three operations share the
same bundle-identity guard; development or mismatched bundles cannot send under
Terminal's identity. Delivery never requests authorization and asynchronously
logs native submission errors without blocking message processing. Each notification
has a distinct request identifier so repeated messages do not replace one another.
Quiet/provisional access is shown as limited. A macOS snapshot reporting undecided
or denied authorization alongside enabled alerts is contradictory: it reports
unknown rather than a grant or a blocked-permission reminder. Windows checks the
installed application's ToastNotifier setting using the same app identifier as
notification delivery. Native failures, uninstalled development binaries and
unsupported desktop queries report **couldn't be verified**, never an assumed
grant or denial. Linux has no portable per-application permission query or
notification-settings URI, so the row provides manual desktop instructions.
The opt-in Rust control `notifications::tests::mac_packaged_permission_and_delivery`
runs from a bundled test executable with the isolated identifier
`com.mesh-talk.notification-validation`. Set `MESH_NOTIFICATION_NATIVE_EXPECT`
to the expected status and `MESH_NOTIFICATION_NATIVE_DELIVERY` to `present` or
`absent` independently. Only an operator-set
`MESH_NOTIFICATION_NATIVE_REQUEST=1` requests authorization. Run the ignored test
alone after each system-setting transition and after restarting its process.
The hosted macOS coverage owner also runs this exact instrumented test in a
fresh temporary bundle with `MESH_NOTIFICATION_NATIVE_EXPECT=unconfigured`,
`MESH_NOTIFICATION_NATIVE_DELIVERY=reference` and authorization requests forced off.
It independently requires raw native authorization to remain not determined before
and after submission; observation may be prompt or unknown depending on the native
alert setting. Notification Center availability is separate from alert permission:
[its setting](https://developer.apple.com/documentation/usernotifications/unnotificationsettings/notificationcentersetting)
cannot be inferred from authorization alone. The hosted control independently
constructs a direct native reference request, submits the product request, and
requires matching observed title/body delivery within the same eight-second window.
Both absent must remain absent through that window; either asymmetric result fails.
The explicit operator `present` and `absent` expectations remain independent.
A test-only guard rejects an attempted authorization call before reaching the OS.
This baseline does not replace operator-controlled grant/revocation acceptance.
It verifies real permission and Notification Center delivery without accessing
account data; it does not certify visible banners under Focus or system suppression.

OS authorization does not prove an alert appeared: Focus, Do Not Disturb, sound,
badge and presentation choices may independently suppress it.

The native module `src-tauri/src/notifications.rs` owns OS checks, explicit
permission requests and fixed settings destinations. The typed notification IPC
adapter and `frontend/src/lib/notify.ts` share observations; the settings controller
remains the owner of saved preferences. Focused unit and browser tests cover
state transitions and recovery. Real packaged-app permission dialogs, settings
navigation and notification presentation still require native platform evidence;
browser mocks do not certify those boundaries.

## Message Yourself and linked devices

**Message Yourself** is always available after the account is ready, including when
no peers are online. Text, stickers and file cards use the account's ordinary
conversation history. Acceptance saves them locally; it does not promise that
another device has received them. Personal messages do not expire automatically.

In **Link a device**, **Message history** controls sharing and receiving available
messages and file information with certified devices on your account.
**Attachments** independently permits sharing and downloading the available file
bytes. Both endpoints must permit the relevant category. Turning these off does
not disable conversations with other people or groups.

The group directory remains available across linked devices independently of
these optional data switches. It contains descriptive group and member facts,
including references to legacy groups on another device; it contains no message
bodies or sending keys and does not grant access. A reference remains read-only
until the device obtains the group's validated state.

Upgraded devices can synchronize file cards without downloading their contents.
Older devices retain their existing attachment-coupled metadata behavior; the
linked-device status explains when an upgrade is needed. Choosing no history
before linking requires a source device supporting that choice; an older source
must be upgraded rather than transferring history first.

Synchronization resumes when a trusted source is reachable and still retains the
selected data. Local retention and deletion can remove that source; this feature
is not an unlimited cloud archive. A local save remains useful while offline.
The recent page displayed when opening a conversation is independent of this
sync permission. Eligible older history can still arrive from a linked device
that retains it.

## Favorites and linked-device permissions

**Favorites** is separate from the self-chat **Message Yourself**. It stores useful
message snapshots with editable searchable descriptions and per-message notes.
Both linked devices must enable **Message history** to exchange Favorites,
including notes and removals, and **Attachments** to exchange retained file bytes.
Disabling sharing preserves local favorites. See [Favorites](favorites.md) for
retention, compatibility and file-size limits.

## Network preferences and effective behavior

**Local mailbox** is optional and off by default. Under Delivery, choose
whether to send or receive private messages, select a trusted device, and
add the other person's device. Both people must choose the same helper. In
Network assistance on the helper, enable temporary storage and approve both
devices. Select devices while they are visible on the LAN. Compare the device
ID with the owner before granting access. A dedicated post office is optional.

The recipient must connect once to authorize deposits before going offline.
Keep the helper running and unlocked during deposit and collection. The
sender and recipient need not overlap. The helper can see device identifiers
and traffic timing. The authorization expires within 72 hours and may renew
while connected. Removing a contact stops local use immediately and requests
revocation if reachable. An unreachable helper can keep the previous grant
until expiry. Disabling hosting clears its queue. Pausing assistance blocks
access while keeping unexpired items. A stored copy does not mean delivered.

When **Send via a trusted device** is enabled, open **Messaging & delivery**
to check the last outgoing permission verified and the last storage confirmation
in this session. These are separate observations across all contacts and can
refer to different messages. Neither proves current storage or recipient
delivery. Check the message in chat for recipient status.

Open **Network assistance** to see uploads for others since this runtime
started. Refresh to read the latest group history, cached attachment, call
and local mailbox totals. These count successfully sent application data,
including retransmissions. They exclude personal traffic and transport overhead.
They are not a carrier data meter. No per-contact ledger is kept.

While signed in and unlocked, choose **Pause Network Assistance for 1 Hour**
from the tray. Choose **Resume Network Assistance** to end the pause early.
Incoming help and personal sends continue. Resuming applies the latest saved
choices, including restrictions added during the pause. Signing out or restarting
clears the temporary pause, counters and confirmation times.

**Help other members** controls contributions from this account on this device.
Turning it off preserves the selected options and group permissions. Your own
sends and linked-device sync keep their separate permissions. Other devices do
not inherit this choice through account sync. Existing installations keep
sharing history where permitted, sharing cached files automatically and using
their saved voice preference. New voice forwarding permission defaults to off.

- **Share group history** lets members catch up on messages written by others.
  A group's sharing restriction still takes precedence.
- **Share cached attachments** offers Off, Automatic and Always. Automatic
  pauses on restricted or unknown networks. A temporary exception ends on
  network-cost change or sign-out. Always permits metered use across sessions
  and never overrides a group restriction. There is no daily quota.
- **Group call assistance** appears when calls are enabled. Compatibility calls
  require a standing forwarding preference. A meeting-specific permission in
  shared-route calls cannot override the device switch.
- **Help from other members** in Messaging & delivery controls incoming history,
  attachment sources and member call routes independently. Disabling a source
  can leave gaps until the original sender or another allowed source returns.
  A file still requires normal download approval. Post-office delivery has
  separate controls under **Advanced delivery settings**.

Saved preferences and current permission are separate facts. Disabling post
offices retains send/receive, discovery and preferred-relay choices. Dependent
controls are disabled with the reason shown; re-enabling the parent restores the
saved choices rather than resetting them.

- **Built-in Tailscale** manages a separate account-backed node in
  [desktop releases](../../tools/mesh-talk-net-tailscale/README.md#desktop-enrollment-and-recovery).
  It stays off until enabled and requires macOS 13 or newer on Mac.
  Sign in through the browser and bind each verified Mesh Talk device to
  its selected node on both machines. Disconnect preserves those bindings.
  Sign out clears them locally. This setting is independent of routed discovery.
  Use **Test path** on an active binding to sample the current path.
  The panel distinguishes a slow node status lookup from a missing reply
  and shows when it sent a second probe. The displayed time measures the
  responding probe. A [probe result](../../tools/mesh-talk-net-tailscale/README.md#path-evidence-and-pending-replies)
  cannot identify the route taken by an earlier message or establish delivery.
  During a temporary interruption, leave the original message pending.
  Message details show whether another attempt is scheduled. If retries
  have paused, check the binding and reconnect once the network returns.
- **Device discovery scope** offers **Local network only** and **Local and routed
  networks**. Local-only discovery uses recognized physical Ethernet/Wi-Fi
  interfaces and suppresses routed public discovery and post-office directories.
  Routed discovery also uses optional local Tailscale and EasyTier inventories;
  it does not enable post-office discovery. **Add device address…** opens the
  existing manual-address connection flow for other networks or unavailable
  clients. Existing authorized connections remain governed by their permissions.
  The saved `physical_lan_only` value and default are unchanged, so older settings
  retain their meaning. This control is not a connection firewall.
- **Invisible mode** suppresses public disclosure. Public bridge discovery stays
  inactive while invisible, even when its saved preference is enabled. A privacy
  policy that is loading/unavailable is not assumed to permit public disclosure.
- **Send off / receive on** is a partial relay mode: file consent and delivery
  confirmations need return controls. Direct peer transfers remain available.
- **Preferred post office** is a stored preference among known direct candidates.
  It is not a statement that the relay is currently connected or carrying traffic.
  Alternatives still need eligibility and a surviving route for fallback.

See the [network architecture](../network-design-reference.md#4-settings-and-deployment-configuration)
for the complete protocol boundary. Visibility, content admission and physical
reachability remain distinct.

### Declared group sharing

In **Network assistance**, turn on **Only share cached files with declared
sharers** to limit copies of other people's group attachments. The default
is off. This choice applies to the current account on this device. It does
not filter original sends, ordinary messages, calls or client mailboxes.

In the group's settings, **Declare sharing** tells members this device is
willing to share in that group. Merely leaving sharing at its default does
not make a declaration. **Stop sharing** withdraws the offer. **Resume
sharing** publishes it again. Other members apply changes when they receive
the group update. Declaring in one group does not qualify another device or
another group. Clients without a declaration can still receive the original
sender's files.

This is an honor system. Local pauses and network cost limits can prevent
sharing without withdrawing the declaration. No upload history is measured.
Normal membership, file permissions and download consent still apply.

## Device privacy

Choose a different preset in **Privacy & security** to reveal its effects and confirmation button, then
choose **Apply preset**. The backend supplies the resulting canonical values;
the UI does not implement a second preset normalization policy. The preset
changes message previews, idle lock, hidden-window lock, sensitive-copy
confirmation and clipboard clearing. It does not change network visibility,
relay permissions or retention.

Notification preview has one editor in **Notifications & calls**. Its current
value and a link to that editor appear in Privacy & security. Individual changes
select the derived **Custom** state. Notifications-off keeps the saved preview
preference while making it inactive. See [privacy controls](privacy-controls.md).

## Receiving and saving files

Receiving approval and destination are separate decisions. The receiving default
chooses whether attachment transfers need consent. A conversation's attachment
settings can override that default. The download destination chooses where files
are saved; it does not grant transfer consent. After an accepted attachment has
finished transferring, the desktop saves it automatically to the configured
folder (or the system Downloads folder). Completed file cards reveal the local
copy; a failed write provides a retry action.

An unavailable receiving policy displays an unknown state with Retry. It does
not show an assumed Ask/Automatic choice as the persisted setting.

## Retention and backup

History & backup shows the logical size of retained sent messages, received
messages and file cards for this account, including group conversations. The
on-demand measurement reads the three published transcript counters. Attachment
contents, transfer chunks, independently retained Favorites, downloads, database
overhead and backup files are excluded. Clearing transcript rows reduces this
figure even when the database keeps disk space for reuse.

At 1 GiB the page suggests reviewing retention or creating a backup. It never
changes retention or deletes data on its own. Forever remains the default.
Deleting visible history may leave signed synchronization records and exact local
deletion evidence, so shorter retention does not promise immediate disk savings.
Exact local deletion records are kept on disk so older copies from linked
devices cannot restore a deleted message. Repeating the same deletion reuses
its record. Distinct deleted messages can increase metadata storage, which is
included in the profile's logical size. See [backup recovery](backup-recovery.md)
for which backup formats preserve these records across restore.

History visibility uses the message timestamp and the earlier of its own
expiry and the local retention deadline. Whole days use the existing day
field. Custom windows can be as short as one second. Zero in both fields
means forever. The desktop installs the policy before publishing the runtime.
History, search and reception omit expired content, and open views use the
shared deadline scheduler. Background reclamation keeps the existing hourly
cadence while the account is running. Sleep or shutdown can delay it. This
does not guarantee secure erasure or affect independently saved copies.

When extending a window, the native writer commits the previous cutoff with
the new preference. Messages through that timestamp stay hidden even on late
arrival, restart or failed cleanup. This local cutoff never changes a signed
message or its delivery deadline.

History retention belongs to the signed-in account on this device. Changing it
does not change another linked device's retention or delete its history. Older
shared retention values and removals are ignored; existing local values stay
in effect. Linked devices may retain different amounts of history.

Shortening retention means changing Forever to a finite window, or reducing an
existing finite window. The confirmation states that eligible local history is
deleted immediately; increasing the limit later does not restore that history.
Cancel leaves the old value. **Create a backup first** opens the existing backup
workflow without saving the shorter retention window. Increasing retention or
selecting Forever does not require a destructive-change confirmation.

**Move to another computer** and optional 2 GiB volume splitting apply only
to the current local export. A new dialog starts with the standard scope.
See [migration contents and limits](backup-recovery.md#move-to-another-computer).

Last-backup status is available without preparing a recovery key. First-time
backup setup asks the user to save and acknowledge one reusable recovery key;
later exports use the encrypted saved key without a typing challenge. The selected
destination and signed-in Google connection are remembered for manual backups. The
native destination picker is guarded against duplicate requests and stale
owner/view completions. Restoration starts on the sign-in screen, as described
in [backup and recovery](backup-recovery.md).

## Implementation ownership and verification

`frontend/src/features/chat/SettingsDialog.tsx` owns dialog composition and
navigation. Its `settings/` directory owns category pages, shared accessible
rows/error presentation, a pure permission/retention model, and the controller.
The controller uses `settingsDialogSession.ts` for owner/view validity and the
IPC adapter's serialized read-modify-write queue. Preset effects and durable
settings remain authoritative in the host.

Attachment policy and backup retain their own domain-specific authorization and
lifecycle guards; shared presentation does not merge their persistence models.
The old anchor-scroll module was removed. See [module ownership](../architecture/module-boundaries.md).

Focused coverage includes category/navigation consistency at 1440×1000 and the
760×520 supported minimum, retention cancellation/confirmation, shared preset
state, relay dependency combinations, failed reads/writes, owner-generation ABA,
native picker cancellation/rejection and recovery challenge gating. These browser
checks use mocked native IPC; they do not certify native OS dialogs, screen
readers, or physical-network delivery. Full-suite gates remain separate.

## Help navigation

**More → Help** links task guides to the relevant settings category. An explicit
help action can select a category and focus its control after loading, without
changing the saved value. Opening Settings normally still starts at App behavior.
See the [user guide](../help/README.md).

### Native notification previews

Native previews use conversation names for groups and contact names for direct
messages. Group bodies prefix the sender name. Local contact/group aliases take
precedence over known names; account profiles and retained verified routes provide
offline names. Missing names use a readable localized fallback, never an internal
account, device or conversation fingerprint. Names are presentation, not identity
or authorization evidence.

The existing reception worker prepares at most eight previews per observation
before the main-thread presentation fence. It performs no network lookup, starts
no new timer and retains only that batch until presentation or cancellation.
Group names use point lookups rather than enumerating group history. Aliases are
read once per nonempty batch and revalidated against the originating login and
lock revision. There is no additional startup or idle work.

Inline images, videos and validated stickers have type-specific summaries;
ordinary attachments show a sanitized basename. Protected attachments never expose
filenames or sticker metadata. Disabling previews or locking the app still hides
identity and content. The active renderer supplies its interface language; without
it, preparation uses the saved account language and then English. Native previews
are capped at 80 characters and titles at 80 characters. Existing catch-up alert
policy and runtime cancellation retain ownership of delivery.

Regression owners are `events::presentation::tests::`,
`events::notification_policy_tests::` and `reception_host::`. Native OS rendering
and delivery still require an installed application check on each supported OS;
unit tests do not certify system banner appearance.

## Desktop chat translation

Both selection panels remember the last service chosen for this account on
this device, including after restart. The first choice is Apple on-device
translation. Removing or replacing the selected AI profile resets the choice
to Apple. The preference stores only a service identifier. Selecting text
alone never uploads it. The action names the service before activation.
Opening the panel translates immediately with the remembered service.
Choosing a service or target language translates again. With Google or
an AI profile, these actions send the source to that service.
Editing the source alone does not upload it. Press **Translate** to retry
or translate edited text. No selection changes chat defaults.

In chat history, copy or select text in a visible message without protection or expiry and click
the Mesh Talk icon to translate. The result can be copied. Only editable inputs
support replacement. Scrolling dismisses the history icon.

On macOS, enable the cross-app button in Integrations. It stays off until you opt in on this device, even if you already granted Accessibility access. **Command-C** and
accessible **Copy** menu actions can also show it after a text copy. File
copies and concealed, transient or automatically generated clipboard formats
are excluded. Copying alone never starts a translation. Clicking the icon
reads the same clipboard revision. If the selection cannot be verified,
only copying the translation is available. Background clipboard writes alone
do not trigger the icon.

The icon moves around nearby floating toolbars when macOS exposes them as
separate windows. It stays on the selection's display and checks once more
for toolbars that appear shortly after selection. Controls drawn inside the
same window may not be detected.

In Rex, dragging shows the icon immediately, even when the terminal program
draws its own highlight. Click to use the accessible selection. If unavailable,
Mesh Talk estimates the text between the two visible terminal cells. For
single-line drags that start or end in a small blank margin, it looks inward
for the nearest character. Multi-line drags require exact endpoints. Review estimated text and press **Translate** to send it. Changing the service
or target language during review sends nothing. An accessible selection can
translate immediately on click. Dragging alone sends nothing. If the range cannot be resolved, paste
the text into the source field. Explicit **Select All** can also open the
panel but never uses the entire terminal as a substitute for missing text.

When the terminal program advertises **Control-C** or **Enter** as Copy,
use that command within eight seconds of dragging. In Rex, the icon remains
available and a click can use a single new local clipboard revision since
the drag. Copies that match neither the accessible selection nor the estimated
text require review before translation. In Terminal, iTerm2 and Ghostty,
Mesh Talk checks for a new local text clipboard revision at about 90, 290
and 1200 ms after that command. These terminal fallbacks are copy-only.
Mesh Talk does not send either copy shortcut.

In Rex, drag over a single Codex input line or its last few characters
and click the icon. **Replace in Codex** appears only when the visible
prompt, GPT model footer and selection agree. It assumes the default
Codex editing keys. Do not use it with remapped keys or Vim mode.
If needed, Mesh Talk sends Control-E to move to the end, then checks the
caret. It uses Control-U for a full line or one Backspace per character
cluster for a suffix of at most 32 clusters. It checks each change before
continuing and pastes a single-line result without pressing Return.
The input and translation are limited to 512 UTF-16 code units each.
The clipboard is restored unless another application changes it.
A slow connection or focus change can interrupt an edit after deletion.
Check the terminal before retrying. If recovery appears, **Copy original line** retrieves the original prompt text. History, multi-line selections and
unverified prompts still offer Copy.

While signed in and unlocked, drag, double-click, press **Command-A** or
extend a selection with Shift and arrows. Menu **Select All** also works
when the app exposes the menu action or full range through Accessibility.
For Select All the button follows the last visible character when its bounds
are available. Otherwise it stays near the start of the selection or editor,
falling back to the last click in that app or the pointer. After eight seconds it closes unless the pointer is over it or it has accessibility focus. WeChat gestures offer the button before confirming text because its
editor may omit accessibility attributes. Clicking it can borrow the clipboard
for a targeted copy. The panel opens beside the selection without raising
Mesh Talk and uses its theme colors. Click the Mesh Talk logo to preview the result
and choose **Translate & Replace** in the panel. Option-click the logo to
preview on-device without changing the preferred service. Only **Translate & Replace** or Option-Return writes to the source. Selecting all targets the entire input.
For ordinary editors, replacement requires a focused element and a selection
range. If the app cannot provide them, use **Copy**. Replacement rechecks
the source, range and selected text before writing through the original editor’s
accessibility selection. Editors without a writable selection offer Copy. Replacement
never sends a message. Mesh Talk checks the inserted text where supported.
If it cannot verify the change, inspect the editor before copying manually. An unedited floating panel
closes after two minutes of inactivity. Keyboard input, clicking or scrolling
restarts that interval. When the icon is visible, Control-Shift-Command-T opens the translation panel. Add Option for an on-device preview without changing the saved service.
After a service or language change, use **Copy previous edit** for the last
manual result. Switching applications hides the edited panel within the unlocked session. Returning to the same source restores copy access only.
Closing, locking or disabling the feature clears the draft.
If the floating button setting fails to reach the native monitor, use **Retry**
to send the current choice again.

Open **Settings → Appearance & language → Chat translation** for
defaults on this device. In an ordinary direct chat or group, open **More →
Chat translation** to override those defaults. Choose both sides, received
messages or sent messages. The More menu shows the active target.
**Use device defaults** removes the conversation override. The summary below
the button shows which service and settings will apply. If AI Translation is
not configured, **Set up AI Translation** opens its editor without changing
the service used by other chats.
Automatic translation and draft previews start off. Existing enabled direct
chats retain English for both sides until you change or reset them.

Protected and expiring messages and drafts cannot be translated, even on device.
This includes automatic translation, manual requests, comparisons, selected text
and use as context in direct and group chats. Revealing a protected message
does not enable translation.

Apple translation runs on device on macOS 15 and later. On Windows, Linux
and older Macs the service starts off. Select **Google Translate** or **AI Translation** on any
desktop to translate online. Switching services turns off automatic translation
and draft previews. Turn each back on separately if desired. Check the target
after switching. Unsupported Apple targets switch to English on Google.

**Online translation can expose chat content.** Google and remote AI services
receive the text you translate, including drafts you translate or preview.
With AI context enabled, earlier messages may also be sent. Avoid online
translation for sensitive content. A local endpoint can also forward requests,
so check its configuration before trusting it with private messages.

To compare one message, right-click it and choose **Compare translations**.
Select up to two additional sources and confirm. The three-source limit includes
the primary service. Apple, Google and each AI profile count separately. Select **Hide sources** before confirming
to start blind, then reveal the sources to inspect any failures. This does not change your chat settings.
For ongoing comparison, turn on **Auto-translate messages** in that chat and
expand **Compare translations**. Each checked service receives visible
messages in the selected direction, including earlier messages as you scroll.
This applies to previously selected services too. No background history scan runs. Drafts use only the primary service.
Online services receive the original text and may charge separately. Uncheck a
service to stop new requests. Turning off automatic translation clears the list.
Changing an AI profile removes it from comparisons until selected again.

Results appear under the original as each service responds. Identical translations
share a row. Copy or retry individual results. Open **…** in the comparison and choose **Hide sources** to shuffle
the results, pick a favorite and **Reveal sources** to see who produced it.
For ongoing comparisons the anonymous order and vote follow the cached primary
result across navigation, until reveal, dismissal or cache eviction. A one-time
comparison ends when its message view unmounts. **Preferred service** opens the chat's
service picker under More. Confirming a different service turns off automatic
translation and draft previews.
Hover over a profile name to see the host and model or routing alias.

Google receives the text of each manual request, including a selection or draft you
explicitly translate. It also receives visible messages matching the enabled
directions and automatic draft updates only when preview is enabled. Choosing
Google for device defaults applies to every eligible chat without an override.
Selecting the service or listing languages sends no text. Requests already
sent cannot be recalled. The keyless Google web endpoint may change or rate
limit requests. Mesh Talk makes one HTTPS POST per translation with a 15-second
timeout and a 256 KiB response limit. Failed requests leave the original intact.
No account, contact or group identifiers are included in the form.

In **Settings → Appearance & language → Chat translation**, expand **AI Translation**.
Enter an OpenAI-compatible API URL and API key. The model ID is optional.
Use **Add profile** to save up to ten configurations. Give each a short name
to distinguish them in the service picker and comparison results. Different
models can use the same API URL. Saving a profile does not select it for comparison.
The original profile stays in the first slot. Search for **AI Translation** or
the former name **Custom Relay** to find this section.
A bare host uses
`/v1/chat/completions`. A base path such as `/proxy/v1` gets
`/chat/completions` appended. A complete endpoint also works. Use HTTPS
except on localhost, 127.0.0.1 or [::1]. Redirects are disabled.
**Test & save** asks the service to translate “Hello” into Chinese. Setup accepts
a short, recognized greeting such as “你好” or “您好”, with or without punctuation.
An echo, unrelated reply or unrecognized variation leaves the previous profile
unchanged. This check applies only to the setup sample.
With a blank model, the request omits the model field. If the relay requires
one, setup checks the same API’s model list once for an advertised `default`,
`auto` or `auto/auto` alias, in that order. It tests that alias once and saves it
on success. If none is available, enter a model ID. The setup sequence shares
a 30-second network deadline. Each response is limited to 256 KiB.
No model lookup runs at startup, while idle or during ordinary translation.
The relay may charge for tests and subsequent translations. Enter the key
again for each save. The OS credential store holds the key. The device profile
stores the name, URL, model and a random revision per profile. Saving or removing a primary profile
disables automatic translation and draft previews for all chats using it.
Previous revisions cannot supply cached translations or start queued requests.

Select a saved profile for the chats you want or as the device default.
By default each request sends one text and a translation instruction to the configured
host with the Bearer key and the model when specified. The same direction and draft controls
as Google apply. There is no automatic fallback.

In **Chat translation → Previous messages**, choose Off (the default), 3, 5,
10 or 20 for the primary AI service. Device defaults apply to direct chats.
For a regular group, open **More → Chat translation → Previous messages**
in that group. Each group starts with context off. Using device defaults again
turns group context off. Switching services or replacing the profile clears
the grant. With context off, right-click a message to translate once with up
to five previous messages. This does not enable automatic sharing.

Even with one-way translation, the service can receive earlier text from
both sides or multiple group members, including loaded messages above the
viewport. Names and mentions in message bodies remain visible to the service.
Overlapping requests may send the same text again and cost more.

Only the preceding positions already loaded before the visible target are
considered. For a reply, only the referenced message is used, even after a long
pause. If it is outside the selected window or ineligible, the reply is translated
alone. Ordinary messages use the same window even after a long pause.
For example, with a limit of five, the next morning’s first message can still
include the previous evening’s last five messages. The count below a translation
shows included messages against the limit, including zero when none qualify.
Skipping ineligible rows never expands the window. No older page is fetched. Each excerpt is limited to 500 Unicode characters and the
total to 3,000, prioritizing recent messages. The request distinguishes the
speakers by direction in direct chats and by temporary numbers in groups.
It omits member names and account or device IDs from the speaker fields.
When history is included, the prompt asks the service to preserve uncertainty
about who did what to whom. Check the original if attribution matters.
With no eligible history,
only the target is sent. Temporary groups, drafts, comparison
alternatives and external selections never include history.

Requests time out after 30 seconds with a 256 KiB response limit. After an
authentication, access or rate-limit error, retry the draft or a message manually to
resume automatic requests for that configuration.

For Apple, the list comes from macOS. Installed pairs appear first, with recent targets
prioritized within each section while the conversation stays open. A download label
indicates a pair that may need a download. Choosing it requests system approval
before saving the target. Availability uses English as a reference, or simplified
Chinese for English targets. The actual source and target must both be available.
If a message or draft needs a language, choose **Download languages** to
prepare the detected pair and retry that text after approval. You can also
install languages in System Settings → General → Language & Region.

Right-click a message or focus it and press Shift+F10 to translate it once, hide or copy its translation, or
listen to an English result when a local voice is available. The original stays
above the translation. Copying the original, quoting and forwarding use the
original. Recognition may skip short phrases or mistake their language.

### Translate before sending

In **More → Chat translation**, choose **Draft translation** independently
of automatic message translation. The same choices are available in device
defaults. Existing preview users keep Auto-preview. Other chats start with Off.

* **Off** hides the translation icon and draft language. A shortcut can still
  translate once using the saved language without changing the mode.
* **Manual** shows the icon beside Send for eligible text. Typing alone sends
  nothing to the translation service.
* **Auto-preview** translates as you type. A ready preview replaces the
  whole-draft action. Selecting part of the draft still offers manual translation.

**Draft language** follows the message target until you select a different
language. For example, read messages in Japanese and write replies in English.
This uses the primary service even when comparison is enabled.

* In the composer, press **Command+Shift+L** on Mac or **Ctrl+Shift+L** on
  Windows and Linux, or click the translation icon beside Send. This translates
  just the selection, or the whole draft if nothing is selected. Both automatic
  translation and preview can stay off. An online service receives the requested
  text even with preview off. It may charge for the request.
* Change or clear the binding under **Settings → Shortcuts → Translate draft**.
  It applies only to this account on this device and never registers globally.
  An existing screenshot shortcut takes precedence over the default.
* With **Auto-preview** enabled, a ready preview can be applied
  using **Tab** or **Use translation**. Press **Escape** to dismiss it before
  tabbing away. Shift+Tab keeps its normal navigation behavior.
* Press **Escape** to cancel a pending replacement. Editing or leaving the
  input cancels replacement too. A request already sent cannot be recalled.
  Send waits for you to review the result and send explicitly. Immediately
  undo the replacement with **Command+Z** or **Ctrl+Z**. The composer retains
  one undo step in memory until another edit or a change of context.
* Code blocks, protected and expiring drafts are excluded. A changed link,
  mention or paragraph structure can prevent replacement.

The desktop device profile owns defaults and up to 2,048 overrides per local
user and account. The host reads at most 1 MiB. No message or translation
is written to disk by this feature. The unlocked account session reuses up to 512
completed translations or unchanged results across eligible conversations.
Keys (including original text), row lookup hints and output together are limited to 1,048,576
UTF-16 code units, evicting the oldest entries first. Reuse requires matching
user, account, session generation, conversation, message ID, text, direction,
automatic eligibility, service, target and any supplied context. Drafts, expiring messages and errors
are never cached. Personal storage, empty views and read-only history cannot
use translations but preserve other conversations' results. This also applies
when navigation unmounts the entire chat page. Locking, signing
out or switching accounts drops the cache. While local settings reload, up to
512 conversations can restore a previous automatic result using the last
confirmed service, direction and target. Only a fresh policy can start work.
A failed read removes the restored display. Changes to device defaults clear
display hints. A hit cannot grant permission to translate or show hidden text.
The unlocked session remembers up to 2,048 hidden message IDs across chats,
scoped by conversation and evicting the oldest first. Hiding applies during
settings reads too. Choose Translate again to reveal a hidden result.
Missing-language indicators follow individual mounted failures.
The virtualized list supplies the row bound and owns scroll
anchoring. All services share one visibility observer per message. Fresh
offscreen rows wait for intersection before eligibility checks. A bounded row
hint allows an exact cache check before intersection, never a request. Each service runs at most one translation at a time, independently. Manual requests take priority over
pending rows. Input is capped at 4,000 characters. Draft previews wait for 450 ms
of inactivity. The Swift deadline is 15 seconds, or five minutes for an explicit
download. A dispatched job may fill its original session cache after a row
unmounts. Queued rows recheck that cache before dispatch. There is no idle polling,
history scan or cloud fallback. Exclude temporary chats, personal storage,
protected, expiring or concealed text, recalled items, attachments, stickers and code blocks.

For native acceptance, check the signed app on both architectures, including
startup on older systems. Check offline translation of installed pairs,
download approval and cancellation, lock and account switches, local speech,
keyboard navigation, scroll position and return to idle with populated history.
