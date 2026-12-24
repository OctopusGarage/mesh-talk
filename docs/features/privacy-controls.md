# Privacy controls

Open **Settings → Privacy & security** to choose and apply a device privacy preset. The presets
change notification previews, automatic locking, and sensitive copying:

| Level              | Message previews | Automatic lock   | Lock when hidden | Copy confirmation | Clipboard clear  |
| ------------------ | ---------------- | ---------------- | ---------------- | ----------------- | ---------------- |
| Balanced (default) | On               | Off              | Off              | Off               | Off              |
| Private            | Off              | After 10 minutes | Off              | Off               | After 60 seconds |
| Strict             | Off              | After 1 minute   | On               | On                | After 30 seconds |

Choose **Apply preset** after selecting a preset. Notification preview has its
editor in **Notifications & calls**; Privacy & security shows its current value
and links to the same editor. Changing an individual protection switches the
level to the derived **Custom** state. Network and relay permissions are unaffected.
**Lock now** hides chats while background delivery continues. macOS unlock uses
system device-owner authentication (Touch ID or the Mac login password); other
platforms use the Mesh-Talk login password. Clipboard clearing is best effort and only clears
text while the clipboard still holds this app's copy.

Privacy & security shows the acknowledged device settings separately from an
unapplied preset. It also shows whether saved login is enabled, the local agent's
actual running status, and the number of selected conversations. **Manage agent
access** opens the **Agent access** settings page; viewing or retrying the
status does not grant or revoke access. A status-read failure remains unknown.

Agent authorization may be temporary or continuous. Its expiry and renewal
rules, and the content-free recent activity view, are owned by the
[local agent guide](bot-integrations.md#lifecycle-and-authority).

## Startup verification

On macOS, **Settings → Privacy & security → Verify at startup** controls automatic
sign-in independently of **Stay signed in**. It defaults on, including after
upgrading an older installation. When on, a cold automatic sign-in asks for Touch
ID or the Mac login password. Cancelling returns to manual sign-in without deleting
the remembered credential. Reloading an already unlocked window does not repeat it.

Turn it off to restore the saved session without startup verification, including
after replacing the app with an update. This mode stores an encrypted login
credential and its random encryption key together in the private application data
directory (`saved-sessions/`), with user-only filesystem permissions. It protects
against plaintext disclosure and access by other ordinary system users; it does
not isolate credentials from other processes running as the same user, an
administrator, or a copy of the complete recovery file. This preference stays on
this computer and is never synchronized through account preferences.

Changing the mode requires an unlocked signed-in session and one identity
verification for that change. The backend migrates the credential from the active
session; it does not need to read the previous Keychain entry when turning startup
verification off. A failed migration does not acknowledge the new setting.
Turning verification back on saves protected credentials and removes local
recovery before acknowledging the protected mode. Old Keychain entries may remain
until sign-out; convenience startup never reads them or falls back to them.

Turning **Stay signed in** off prevents automatic sign-in in either mode and
withdraws the remembered login before credential cleanup. Signing out removes
both kinds of saved credential. Idle locking, hidden-window locking and sensitive
operation verification keep their separate settings and authorization rules.
Native cross-update behavior must be verified with two packaged builds; mock
credential providers and browser tests cannot certify macOS prompt behavior.

## Verify sensitive operations

Mesh-Talk requires fresh identity verification before weakening device privacy
settings, enabling saved login, enabling local agent access or expanding its
selected conversations, creating a local or Google Drive backup, and starting or
joining device linking. Changes that strengthen protection and revocation of
agent access do not require verification. Ordinary appearance changes do not
require verification either.

macOS uses system device-owner authentication. Windows and Linux request the
Mesh-Talk login password. Verification authorizes only the pending operation;
it does not leave settings unlocked or unlock messages. Cancellation or failure
does not authorize the sensitive operation. Locking, signing out or replacing
the session invalidates pending authorization. The native backend enforces this
boundary independently of the settings page.

During device linking, the native backend verifies identity before expanding
the selected synchronization scope. The source code stays concealed until its
preference and history preparation completes; failed preparation retires that
code. Successful verification followed by a later preparation/network failure
does not roll back independently committed synchronization preferences.

This verification controls supported application operations. It does not stop
software with permission to modify application files or inspect the device.

## Hide a message on this device

At sign-in, message previews stay concealed until the native marker set loads. Legacy browser markers migrate once for their local user. Cleanup resumes after interruption, and the native set remains authoritative after removing a marker.

Right-click a retained message in a conversation and choose **Hide on this device**.
Its place, author and time remain visible. Click the placeholder to view its contents
for up to 30 seconds. Switching conversations, leaving the window or locking the app
conceals it again. Choose **Remove local hiding** to restore the usual presentation.
Sender-required verification still applies.

This preference covers text, replies, code, stickers and attachments, including
videos, folders and forwarded records. Viewing the card and opening its attachment
are separate actions. The sidebar and reply previews stay concealed during a reveal.
Hidden messages are omitted from desktop search and the history browser.
The desktop backend stores a marker under the signed-in local user’s profile,
scoped to the conversation and message ID. It commits the change before the UI
confirms it. Messages stay masked while these preferences are loading.
Other devices and independent copies such as previously forwarded messages keep
their own presentation.

## Protected messages

Choose a protection mode beside the message composer before sending text or an image:

| Mode | Viewing behavior |
| --- | --- |
| Normal | Display the message normally. |
| Click to view | Conceal the body until the viewer explicitly reveals it. |
| Verify to view | Require the same authentication as the app lock before revealing the body. |

The choice applies to text messages, including text replies, and images selected,
pasted, dropped or captured as screenshots. It returns to Normal after successful
acceptance. Protected text waits for durable acceptance: a rejection preserves the
composer text, reply and selected mode, and removes its temporary outgoing bubble
so the composer is its only retry owner. An image transferred to the local outgoing queue is retried from its
message bubble if native acceptance fails; it is not also retained as a second
composer retry. Images refused before that transfer stay in the composer. Failed
images and the remaining items of a partial batch retain their captured protection
for retry, while only durable acceptance resets the selected mode. Videos, generic
file attachments, folders and stickers do not support protected sending; they
cannot be sent in a protected mode. Protected images use the existing supported
raster-image formats and 16 MiB inline-image limit; unsupported formats and larger
images are rejected before acceptance.

The message keeps its place, author, time and delivery status. A reveal displays
only that message for 30 seconds, beginning when its content appears. Reading
or interacting with it does not extend the deadline. Use **Hide** to conceal it
sooner. Leaving the conversation, moving away from the app, locking or signing
out also conceals it. Each subsequent reveal starts a new 30-second period;
Verify to view requires authentication again. Each device reveals independently,
including the sender's devices. Opening a message never unlocks the app or
other messages.

Protected content is omitted from ordinary history responses, notification and
conversation previews, reply quotes, accessibility summaries and text search.
The desktop retrieves the body through a separate exact-message command after
checking the current local user, desktop session and participant runtime. A
message recalled or expired while authentication was pending cannot be revealed.
Revealed content stays in the local message view rather than the shared chat
cache. Protected images have no thumbnail before reveal, and their temporary
preview is released when concealed. Ordinary image reads and exports cannot
bypass protection; copying, forwarding and saving are unavailable for protected
messages. Protected messages cannot be added to Favorites, individually or as
part of a selection; the core rejects the entire selection before retaining any
snapshot or attachment. Favorites does not provide a separate unprotected view.
The same exclusion applies to portable Favorites backup and new-member channel
history copies; protected rows do not consume the invitation history budget.

The 30-second period controls screen visibility, not message retention. Existing
expiry and recall rules continue to apply. Protected content remains in the
encrypted history store and follows ordinary eligible history synchronization
and recovery. Use an updated client on each viewing device. Expiry-aware older
clients reject the reserved protected-text framing; clients predating expiry may
show opaque encoded text instead of a useful message. They cannot use the
protected reveal interface. Protected images do not downgrade to ordinary image
offers for older clients.

These controls reduce accidental disclosure by supported clients. They cannot
prevent screenshots, photographs, a modified recipient client or inspection of
an already compromised device, and do not promise secure erasure of browser
memory after display.

## Network privacy and contact lists

**Settings → Network & delivery → Invisible mode** stops public presence
announcements. Accounts you manually allow under **Reply permissions**, and
accounts you contact first, can reach you while invisible. Existing joined
groups keep group-only access. The permission list is saved for the signed-in
user on this device; it does not sync to other devices. Offline relay delivery
requires a manually allowed trusted relay account. Invisible mode is not IP
anonymity: old packets and a network port scan can still reveal the device.

Once the local node is ready, the sidebar shows your presence dot only after it
has read the current user's visibility setting. If that read fails, the app
retries when the window regains focus or during its five-minute foreground
recovery cycle. Successful reads retire the recovery subscription.

The same **Network & delivery** page separates:

- **Use post offices**: master switch for relay data and directory participation.
- **Send / Receive through post offices**: independent content directions. Sending
  off also withholds relay receipts and file decisions; receiving off prevents
  content admission but is not a zero-wire-byte guarantee.
- **Discover peers through a post office**: opt into public participant introductions.
- **Device discovery scope → Local network only**: exclude routed public discovery
  (including Tailscale and EasyTier) and bridge directories, while retaining
  permitted physical-interface disclosure. **Local and routed networks** allows
  these optional discovery sources; post-office discovery stays a separate choice.
- **Preferred post office**: select a known direct LAN/Tailscale candidate and
  retain alternatives. A known candidate is rechecked when actually connected.

These are device-local choices. Directory opt-out and physical-only discovery do
not revoke an explicit authorized contact or create an IP firewall. Direct peer
communication remains independent of relay direction settings. The full matrix
and startup/live-change contract are in the
[network baseline](../network-design-reference.md#4-settings-and-deployment-configuration).

**Settings → Privacy & security → Hidden contacts** removes selected accounts from your
local contact lists and direct-message search. It keeps their history and does
not stop their messages or calls. Shared groups are unchanged. This is a local
view setting, separate from invisible mode.

Right-click a contact and choose **Delete contact** to remove the chat through
account-private controls shared with certified linked devices. The confirmation
dialog optionally requests history cleanup; each device confirms its own cleanup,
and completed erasure cannot be undone. Other accounts keep their own copies.
Deletion survives restarts and is separate from Hidden contacts. Discovery alone
does not reopen a removed chat; a new incoming message can make it visible again.
Deletion does not block new messages, revoke verified identities or change shared
groups. See [personal conversation removal](../../GLOSSARY.md#conversations-and-history).

### Discovered contacts without chat history

An account that has never had durable sent messages, received messages or file
cards is retained while online. After all its ordinary certified devices go
offline, the next existing roster observation starts a local 24-hour grace
period. Returning online cancels that deadline; a later disconnect starts a new
24-hour period. Public Online uses the same fresh observations and bounded
reconnect tolerance as the presence UI, not mere retained dial routes. Explicit
hide/delete controls retain precedence.

After the offline grace period, the host removes the unused contact row and its
local pending-contact record, including its account key and clock. No automatic
expiry tombstone is retained. Stale offline routing records cannot recreate a
contact; a new online discovery can. Protocol identity/routing retention and
personal deletion remain with their existing owners, and automatic cleanup does
not publish a contact deletion or affect delivery, shared groups or permissions.

Any durable message or file history protects the account, including after local
history is cleared or pruned: the authenticated transcript conversation index
retains that historical fact. Sticky history facts from older journals remain
protected too. History erased before either evidence source existed cannot be
reconstructed. Classification failures never authorize reclamation.

The host checks indexed conversation metadata in batches of at most 128 without
reading message bodies, including pending contacts absent from the live roster.
Its existing local journal holds online/pending contacts and sticky historical
facts for at most 4096 accounts and 512 KiB per local profile/account. Reclamation
releases pending-contact capacity. At capacity, untracked online contacts remain
visible; no unbounded tracking is added. An entirely absent peer remains visible
through its recorded grace period. Existing offline deadlines survive restart;
if no observation exists for downtime, restart starts the grace period
conservatively. Older first-discovery clocks cannot establish offline age and are
migrated conservatively when read. Unreadable journals are preserved for recovery.
Unchanged online or offline observations do not write the journal.

Cleanup reuses the existing roster/presence invalidations, activation/recovery
reads and earliest-contact-deadline scheduler. It adds no thread, recurring poll
or independent cleanup task, and need not run at the exact expiry instant. Online
and history-protected rows carry no contact-expiry deadline. When pending work is
gone, no contact cleanup timer remains. Unchanged heartbeat presence reuses the
account list; online/offline transitions recheck it.
Repeated backfill from an unmapped device shares a two-second leading/trailing
refresh window with at most 256 device hints and one pending deadline. The first
message from a distinct device still triggers prompt eligibility checking; an
in-flight read can publish while same-device receipts continue. Drained work
leaves no timer. Device hints never establish account identity or history.

## Exposure by observer

Evaluate confidentiality and linkability separately. Passive observers,
authenticated peers, authorized recipients and optional relay operators have
different views. An administrator with access to a local endpoint or an
exported file is a separate threat.

| Surface | Protection and residual exposure |
| --- | --- |
| Local sign-in and profile | Local credentials, encrypted profile storage and account/device signing keys protect different assets. The authenticated runtime handles live key material. App lock controls app access but does not evict live keys. See [startup verification](#startup-verification) and the [storage architecture](../ARCHITECTURE.md). |
| Physical LAN discovery | A passive observer on a reachable discovery segment can see source addresses and readable [signed announcements](../../crates/mesh-talk-core/src/discovery/announce.rs), including identity keys, display name, listener port and the account certificate when present. Signatures authenticate those facts. Stable fields and timing permit correlation. |
| Direct chat, history and files | [Noise and signed reconciliation](../network-design-reference.md) protect authenticated application traffic. Network observers can see socket endpoints, packet sizes and timing. The direct endpoint knows its authenticated counterpart and gains only the content authorized by membership, history and file policy. |
| Post-office custody and federation | [Opaque mailbox protection](../network/post-office-metadata-privacy.md) keeps inner content encrypted for the recipient under its documented key assumptions. A relay sees the directly connected device’s authenticated identity and IP address, mailbox pseudonyms, size buckets and timing. Uploads and retrievals for one mailbox can reveal which devices likely communicate. Trusted federation participants may correlate the mailbox pseudonyms they share. |
| Calls and screen sharing | [Call signaling and media](../network-design-reference.md#f-calls-live-signaling-and-separate-media) use separate paths. Authorized participants receive the media. ICE and the established media route have their own address exposure. Post-office mailbox delivery does not provide a call media relay. |
| Temporary browser review | [LAN review](lan-review.md) sends selected text and the link using HTTP. A recipient or LAN observer may retain an authorized response. Lock, logout, expiry and revocation stop future admissions; an already authorized response may finish within its deadline. |
| Diagnostics and exports | A desktop session must still hold its original session and lock revision when a background sample or log read is released. Lock and logout retire monitoring. The log tail comes from app-wide files and may include earlier sessions, identifiers, paths, addresses or errors. Show and Copy expose raw text. Save support summary exports only build/platform, sample size, record and severity counts, and the observed renderer-failure flag from the retained tail. Review raw text before sharing. An explicitly admitted file export may finish after lock. |
| Backup and integrations | [Recovery-key encryption](backup-recovery.md) protects archives under its documented key assumptions. A storage provider can still see archive metadata and service activity. [Integration grants](bot-integrations.md) restrict approved access. Recipients and external consumers may retain data already disclosed. |

### Reducing address and identity exposure

Restricting public discovery and optional origin disclosure can reduce
application-level identifiers visible outside the permitted audience. An
indirect data path can avoid giving the other endpoint a direct connection
address for that path. The intermediary still observes connection endpoints
and traffic patterns. A separate direct, discovery or media path can expose
additional addresses.

Requiring indirect delivery everywhere would add a dependency on relay
availability and capacity, change latency and energy costs, and require
separate acceptance for discovery, calls and offline recovery. Stable
account and device proofs currently support contact trust, key transitions
and synchronization. Any change to those proofs, default discovery or route
policy requires an agreed observer model and compatibility evidence.

## Limits

Files exported outside the encrypted app store and text copied to the clipboard
can be accessed by the operating system or other apps. A company-managed device
may observe the screen, input, files, and network activity. These controls reduce
app-created exposure; they cannot prevent device-level monitoring.

Pasted attachments and screenshots may use private plaintext staging files
while an outgoing message is pending or retryable. App-owned staging is cleaned
after acceptance or refusal and stale staging is removed at startup; this is not
secure disk erasure. Inline image reads return bytes without writing a separate
preview file. Downloaded and explicitly exported files remain plaintext at the
chosen destination. Deleting chat history does not delete those external copies.

Temporary device-keystore serialization and decoded secret buffers are wiped
on drop. This reduces residual secret copies; it does not evict live runtime
keys or guarantee erasure of browser, operating-system or process memory.

For implementation details, see [the architecture](../ARCHITECTURE.md). For backup
limits, see [backup and recovery](backup-recovery.md).

## Personal communication controls

Approved contacts only is opt-in for unsolicited personal messages, calls and
file invitations. The existing manual and initiated permissions identify
approved accounts. A local block overrides either permission across devices
with a verified binding to the blocked account. A rejected attempt does not
create a contact request. Existing local history is retained. Joined group
traffic and certified linked-device synchronization keep their own admission
rules. When the mode is on, starting a personal call uses the existing initiated
contact permission so the recipient can answer. The settings are stored in
the encrypted local profile policy.
