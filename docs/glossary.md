# Mesh-Talk glossary

Mesh-Talk supports private conversations between authenticated participants across
local and existing routed networks, with optional peer-operated encrypted custody.
This is the canonical domain glossary. [DDD conventions](architecture/domain-design.md) own
modeling rules, identifier mappings and documentation references.

## Identity and access

**Local user**:
A local sign-in identity and its protected application data. A local user is not
the cross-device mesh account or a network device.
_Avoid_: account ID, device ID when referring to the local login identity.

**Username / account login name**:
The name entered at sign-in. Linked desktop devices use the kept account's same
login name and password. It is distinct from the account nickname and from the
immutable local storage username retained internally for an existing local user.
_Avoid_: account ID, device ID, nickname, storage directory as interchangeable names.

**Local storage username**:
The existing per-device storage namespace for a local user. Account login
migration preserves this name and the local-user UUID; a credential envelope maps
the shared login to the retained local owner and its separate storage secrets.
_Avoid_: account login name, account ID, shared password.

**Display name**:
A human-readable label for presentation. It is neither unique identity nor
proof of authority.
_Avoid_: identifier, verified identity.

**Account**:
A cryptographic identity shared across certified devices. Account identity does
not depend on a desktop login, IP address or display name.
_Avoid_: local user, machine, device.

**Account profile**:
Account-authenticated nickname, biography and avatar, saved through ordinary
profile editing and synchronized automatically. It carries read-only creation
metadata when known; revisions order updates across devices.
_Avoid_: local login profile, device identity, proof of a person's identity.

Linked devices share account login credentials through private account access. Login names remain distinct from public nicknames; device identities and local encrypted-storage secrets remain distinct.

**Device**:
A participant identified by its persistent signing and key-agreement identity.
Restarting a process does not by itself create a new device.
_Avoid_: running instance, account, physical computer.

**Device certificate**:
An account-signed binding of a device's public identity to that account.
_Avoid_: discovery record, membership grant.

**Account group role**:
The account's accepted member or owner role in a channel. Certified devices
present the same account role. The public membership state and verified account
bindings establish that role; device reachability determines execution
availability, not a different role. Legacy public controls retain their existing
signer requirements.
_Avoid_: online status, device approval, shared group reference.

**Account group operation**:
An account-authorized intent to change channel state or send channel content.
Its pending identity is distinct from the public events that commit its effects.
Execution may use an authorized device without changing the account's role or
reattributing existing public events.
_Avoid_: committed event before acceptance, device-specific permission.

**Peer**:
Another known network device, including an infrastructure device when the role
permits it. A peer is not necessarily a person or a channel member.
_Avoid_: user, contact, member as interchangeable names.

**Contact**:
An account represented in local conversation/contact state. Contact visibility
is separate from discovery, delivery permission and channel membership.
Automatic [never-chatted contact expiry](features/privacy-controls.md#discovered-contacts-without-chat-history)
is a local presentation policy, distinct from personal conversation removal.
_Avoid_: online peer, accepted member.

**Desktop session**:
One authenticated local user's login lifetime. A subsequent login starts a new
lifetime even when it belongs to the same local user.
_Avoid_: transport session, ratchet session, account lifetime.

**Participant runtime**:
The active network-participation lifetime of an initialized node. It is distinct
from persistent device identity and the host's login lifetime.
_Avoid_: device, desktop session.

**Integration grant**:
An authorization for a local client to perform specified integration operations
for permitted destinations within its validity period.
_Avoid_: channel membership, device certificate, session token.

## Conversations and history

**Temporary chat**:
An independently invited account group with a lifetime fixed by its creator.
Two accepted accounts use direct controls. More accepted accounts use group
controls. Either transition preserves the conversation and its history.
Only legacy fixed pairs prohibit membership changes.
An authorized message may extend an inactivity deadline up to the chosen
maximum. An explicit end by the owner is final.
See [temporary chats](help/topics/channels.md#temporary-chats).

**Unlimited recall**:
A conversation policy that lets authors recall their own marked messages beyond
two minutes. Both accounts must agree in a private chat. Each account shares its
decision across linked devices. The group owner decides
in a group. Stopping the policy affects future sends. Message expiry still applies.

**Personal conversation removal**:
An account-private decision to remove a chat, optionally erasing its history on
certified linked devices. Durable deletion floors prevent stale private replay;
each device confirms its own cleanup separately. It is distinct from leaving or
dissolving a group, recalling a message and blocking a contact.
_Avoid_: global deletion, completed cleanup based only on a committed group Leave.
See [removal semantics](network-design-reference.md#personal-conversation-removal).

**Conversation**:
A direct or channel conversation whose authorized content can be retained and
synchronized. A UI conversation selection is a view of that conversation.
_Avoid_: transport connection, multicast group.

**Direct message (DM)**:
A message in a direct conversation between account or legacy device identities.
It is not necessarily transmitted over a direct network route.
_Avoid_: direct connection, LAN-only message.

**Channel**:
A conversation governed by signed membership and control state. “Group” is an
accepted user-facing label for this concept.
_Avoid_: multicast group, Noise channel when referring to conversation membership.

**Channel member**:
A signed account grant admitted by the channel's membership state. Certified
devices inherit that account's accepted membership and role without another owner
approval. Legacy channels retain device-scoped authority until a validated,
owner-signed account migration; discovery alone never creates membership.
_Avoid_: discovered peer, invitee, online person.

**Event**:
An immutable, signed, content-addressed protocol record with authenticated
ancestry. Events can represent messages, reactions, membership changes or other
protocol facts; not every event is a user-visible message.
_Avoid_: UI notification, IPC callback, message as a universal synonym.

**Message**:
Conversation content presented as one logical message. Pending UI content and
protocol records are different representations, not interchangeable identities.
_Avoid_: Event ID before acceptance, transport frame.

**Logical file message**:
One accepted file or sticker send, identified independently of its per-device
signed manifests. An authenticated sender binding can associate those exact
manifests with the same logical message. Repeated sends remain separate messages
even when they reuse the same encrypted transfer or have identical artwork.
_Avoid_: file-conversation ID, checksum, timestamp or device-manifest ID as an
interchangeable message identity.

**Device file manifest**:
A signed file offer for one destination device. Its exact event identity remains
authoritative for that device's consent and completion, even when history
projects a shared logical file message.
_Avoid_: logical file message, completed image bytes.

**Outgoing intent**:
A local attempt to send content to a conversation before or while acceptance is
resolved. Its local identity is distinct from an accepted event's identity.
_Avoid_: delivered message, accepted event before acceptance.

**Protected message**:
A text or image message carrying an authenticated requirement to conceal its content
until an explicit local reveal, optionally after the viewer authenticates with
the application's lock mechanism. Each reveal lasts at most 30 seconds on that
device. Protection is separate from retention, message expiry and read state.
_Avoid_: disappearing message, view-once message, password shared by the sender.

**History coverage**:
What this installation has observed of a conversation's retained events. It is
not proof of global history completeness or a read position.
_Avoid_: synchronization complete, all messages received.

**Message Yourself**:
The current account's personal conversation. Its existence does not require a
second device to be discoverable.
UI label: **Message Yourself**.
_Avoid_: second account, temporary local scratch chat.

**Forwarded message**:
A new message sent by the forwarding account using authorized retained source
content. It has its own destination identity and delivery lifecycle. A merged
chat record contains historical display snapshots attributed by the forwarder;
those labels are not new signatures by the historical authors.
_Avoid_: original message identity, authenticated original author, shared source file capability.
See [Message forwarding](features/message-forwarding.md).

**Message follow-up**:
A private, device-local marker pointing to an exact original message until the
local user marks it done. It creates no saved copy, reminder or read receipt.
See [Follow-ups](docs/help/topics/history.md#flag-a-message-for-follow-up).

**Message favorite**:
An account-owned saved item containing one or more ordered message snapshots and
optional personal title, description and per-message notes. It is independent of
ordinary chat retention; explicit message expiry still applies to saved content.
Collection UI label: **Favorites**. An item without
a title is an **Untitled favorite**. Do not use “Saved Messages”
as either feature's UI label.
_Avoid_: Message Yourself, self-chat, pinned contact or pinned conversation.
See [Favorites](features/favorites.md).

**Recovery archive**:
A user-created encrypted snapshot protected by a separate recovery key. Desktop
backups reuse a key acknowledged once and retained in encrypted local-user storage;
older archives still need their original keys. Restore retains account identity
but creates a new device identity. See [backup and recovery](features/backup-recovery.md).
_Avoid_: device clone, device revocation, live synchronization.

## Forum discussions

A **post relay selection** is a reader's choice on one device to save and
serve one signed post revision with the author's permission. A new revision
requires another choice. Stopping relay keeps the private save. See
[optional redistribution](docs/architecture/communication-channels.md#optional-redistribution).

**Discussion grant** binds a post's author account and post ID to an explicit
signed policy for public interactions. It survives ordinary edits. A post
withdrawal closes the discussion once observed.

A **selective grant** permits comments, replies and deletion. It cannot
authorize votes. A **comment relay selection** keeps one other author's
signed comment or reply on this device and allows it to supply the object
or its later removal proof. It grants no permission for the parent, other
comments or the post. See [selective discussions](docs/architecture/forum-selective-relay.md#native-selective-discussions).

A **private comment save** keeps the signed object on one device across
ordinary cache clearing. It creates no public offer. Stopping a comment
relay leaves this save in place unless the comment has been deleted.
See [desktop relay controls](docs/architecture/forum-selective-relay.md#desktop-relay-controls).

**Discussion offer** is a device's voluntary announcement of a grant ID to
an eligible peer. It carries no reading list, vote count or delivery receipt.

A **discussion carrier** is a participant device that opts into forwarding
other accounts' verified interactions. It needs separate permission to
serve the original post. The **actor** is the account that signed an
interaction through a certified device. A carrier can supply that interaction
without becoming its actor.

In the earlier development format, **vote heads** are the verified actions for one discussion and reacting
account that have no admitted successors. An unresolved predecessor prevents
a confirmed local vote. See [native discussion sessions](docs/architecture/communication-channels.md#native-discussion-sessions).

## Mesh Drive

**Personal space** holds an account's files and folders on one device.
A **drive grant** lets a contact account or the current members of an account
group read a selected file through that publisher until expiry or revocation.

**Group file** is a retained copy hosted by a consenting group member.
It remains independent of the uploader’s personal file and any other host.

**Office publication** is an operator-selected file available to enrolled
reader devices. An **office replica** is ciphertext stored for the original
device. Its receipt records storage at a point in time. The publisher
retains the catalog and keys. See [Mesh Drive](features/mesh-drive.md).

## Networking and availability

**Customization library catalog**:
A local presentation index of installed pack IDs, labels, kinds and appearance
choices. Private entries retain local-user/account scope; bundled metadata is
public. The index excludes image URLs, decoded artwork and archives.
Catalog availability does not prove that a selected asset has been hydrated or
that a native transfer source remains available. See the
[loading contract](features/customization-packs.md#runtime-loading).
_Avoid_: loaded artwork, retained media or source availability as synonyms.

**Sticker media**:
A single encrypted image attachment with a source identity and text fallback.
Its exact content is bound by the attachment checksum. Receiving and retaining
the image is independent from installing its source pack in the sticker picker.
Legacy ID-only stickers remain dependent on installed artwork. See the
[delivery contract](features/customization-packs.md#sticker-message-delivery).
_Avoid_: installed pack, delivered image and locally available bytes as synonyms.

**Host machine**:
A physical or virtual computer that can run multiple participant processes with
different device identities.
_Avoid_: device, peer as a hardware synonym.

**Discovery**:
Learning identity and route candidates from supported observations. Discovery
alone establishes neither conversation permission nor successful transport.
_Avoid_: authorization, delivery, presence as an interchangeable operation.

**Personal status**:
A short account-authored description visible to the public profile audience for
24 hours after setting or renewing it. It has no effect on presence or routing.

**Presence**:
This client's eligible public evidence of a participant's availability.
Fresh evidence and displayed online tolerance are distinct: pure local discovery
expires at 15 seconds; cross-network public observations retain Online for up to
120 seconds from the original observation, with a concise slow-connection hint
when freshness expires. This tolerance counts consistently in UI online totals,
but does not create fresh device evidence or prove delivery. Authoritative
withdrawal ends it immediately. Offline is client-relative, not global sign-out.
_Avoid_: global online state, guaranteed connectivity.

**Sibling synchronization availability**:
Fresh evidence that a certified same-account device is eligible for a private
synchronization attempt. This can include authenticated private activity without
public presence. A retained route or certificate alone is insufficient; an
attempt can still fail. The receiving device owns its pull progress and missing
local bytes; the source owns its retained data and its own durable delivery facts.
_Avoid_: public online state, source-owned receiver progress, delivery confirmation.

**Roster**:
A projection of known devices and their observations. A raw roster can include
infrastructure and does not define channel membership.
_Avoid_: member list, people list without role/account projection.

**Physical LAN**:
An interface/subnet discovery scope subject to isolation and firewall policy.
A routed VPN link does not merge neighboring LAN discovery scopes.
_Avoid_: every directly reachable device.

**Direct application route**:
A candidate path to a device without an intermediate Mesh-Talk post office.
The underlying network can itself use a VPN relay.
_Avoid_: physical LAN, guaranteed connection, direct-message conversation.

**Route provenance**:
The source of a learned route, such as local discovery, a routed query or a
post-office introduction. An address prefix is not provenance.
_Avoid_: physical location inferred from an IP address.

**Registration origin**:
An explicitly shared, short-lived relationship between a participant device and
the post office with which it registered. Both parties authenticate the binding;
forwarding preserves its original expiry. It is distinct from the immediate
directory introducer and does not establish physical location. Sharing defaults
off and is controlled by the registering participant device.
_Avoid_: geographic origin, home network, delivery route, inferred location.

**Post office**:
A peer-operated participant that temporarily retains opaque encrypted events.
“Relay” is an accepted role label here; custody does not confer channel membership.
_Avoid_: central server, group member, generic IP router.

**Bridge mode**:
A post office's opt-in directory capability. Client permission to use bridge
discovery and relay federation enrollment are separate choices.
_Avoid_: merged subnets, automatic federation trust.

**Directory introduction**:
Eligible participant information learned through a bridge. Its mailbox route
must not be mistaken for the participant's own transport listener.
_Avoid_: direct endpoint, participant's physical machine address.

**Presence source office**:
The identified visible directory introducer closest to a device's original
presence registration by known trusted forwarding distance. It is client-relative;
an unseen origin can be represented by the nearest visible introducer. Unknown
legacy distance remains unknown. Multiple devices may have different sources.
_Avoid_: physical location, first responder, selected delivery relay.

**Federation**:
Authenticated exchange among operator-approved, equally eligible post offices.
Approval uses explicit device pins or authority-signed network memberships;
network reachability and co-location do not constitute enrollment.
_Avoid_: trust of every discovered relay, mandatory global hub.

**Relay network membership**:
An expiring, nondelegating operator-signed approval of one device fingerprint
for relay reconciliation. Each relay verifies it against a locally approved
network authority and revocation snapshot, bound to the authenticated Noise peer.
It does not grant conversation membership or attest software integrity.
_Avoid_: official-client verification, malware-free device, account membership.

**Anti-entropy**:
Bounded reconciliation of missing authenticated events between authorized holders.
It depends on retained data and available paths.
_Avoid_: guaranteed complete recovery.

**Privacy generation**:
A local policy lifetime used to invalidate work admitted under superseded privacy
permissions. It is separate from account identity and desktop-session lifetime.
_Avoid_: account version, transport session, permanent revocation proof.

## Acceptance and delivery

**Acceptance**:
The core's successful admission of outgoing content into its delivery workflow.
It is distinct from recipient delivery and can outlive a caller timeout.
_Avoid_: sent to everyone, delivered, read.

**Custody**:
Retention of an encrypted copy by an eligible post office. It is not recipient
confirmation, permanent durability or proof that attachment bytes are available.
_Avoid_: delivered, read, backed up forever.

**Recipient confirmation**:
Validated evidence bound to the intended destination. A transport acknowledgment
or relay acceptance cannot substitute for this evidence.
_Avoid_: TCP success, custody receipt as proof of recipient delivery.

**Read state**:
Local observations or explicit actions indicating viewed conversation content.
It is separate from receipt, history coverage and public read receipts.
_Avoid_: delivered, globally read.

**Reception source**:
The authenticated application peer from which this device first retained a
message: its sender account, another member, a post office or a linked device.
It is device-local ingress evidence, separate from authorship, copy custody and
the path through intermediate networks. Missing evidence remains unknown;
importing history does not inherit another device's reception source.
_Avoid_: complete route, file download source, read receipt.

**File availability**:
Whether authorized attachment bytes can be obtained and verified. A retained
message or file manifest alone does not establish byte availability.
_Avoid_: file downloaded because its message arrived.

**Group history replica**:
A retained authorized copy served by an accepted channel member. It is distinct
from an opaque post-office copy whose holder cannot decrypt channel content.
Displayed copy confirmations count distinct external member accounts, excluding
the sender's linked devices. The sender account can share its historical
observations privately across devices; unknown status is separate from zero.
For images, stickers and attachments, this status covers the retained file-message
record; it does not establish complete attachment-byte availability.
_Avoid_: post-office membership, global archive.

**Join-history copy**:
A bounded, owner-authorized copy of retained channel text offered for a particular
invitation and readable only after acceptance. Original IDs and authored times
are retained; the owner attests to the copied content. It does not grant old
sender-chain keys, attachment access or complete conversation history.
_Avoid_: full history sync, original-author signature on the copied plaintext.
See [channel history settings](help/topics/channels.md#history-for-new-members).

**Shared group photo**: Owner-published image shared with authorized group
members. A private group-photo override takes priority for its account; neither
setting changes the owner's personal profile photo. See [group photos](help/topics/channels.md#group-photo-and-personal-overrides).

**Group announcement**: Versioned owner-published current group content,
independent of ordinary message retention and optional pre-join chat history.
Publication cards and device-private reminder dismissal are distinct from
recipient delivery, public read receipts and explicit acknowledgement.
See [group announcements](help/topics/channels.md#group-announcements).

## Peer trust evidence

- **Public profile signature**: authenticates the Account publishing a profile,
  not a person's identity or honesty. It never grants private verification.
- **Account creation time**: immutable metadata recorded with a newly generated
  Account key using the originating device's clock. Unknown legacy dates remain
  unknown; local User registration, backup dates and retired self-declared card
  claims are different facts.
- **First observed by this installation**: private local evidence of the first
  recorded certified Account/Device observation. It is never a public account age.
- **Legacy trust card**: a frozen signed profile/proof format retained only for
  old events and backups. Introductions and creation-witness receipts provide no
  current application workflow or verification authority.

The [profile and verification guide](features/peer-trust.md) owns evidence limits and sharing rules.

**Private account document**:
A typed, account-authenticated versioned record synchronized only among certified
sibling devices under its domain policy. Optional personal data follows its
consent category; group-directory metadata follows the existing mandatory account
topology contract and contains no message bodies or keys. Its signed metadata and deletion
tombstone are distinct from the encrypted content-addressed blob and from public
group authority events.
_Avoid_: arbitrary replicated settings file, public group patch, delivery receipt.

**Shared group reference**:
An account-private descriptive snapshot supplied by a certified device that
legitimately holds the group. It preserves the group's exact identity and known
member facts before another device obtains validated group state. It does not
create membership, management authority, sending permission or receiving keys.
_Avoid_: accepted invitation, backup restoration, device approval, authority grant.
