# Security and privacy requirements for future development

**Status — proposed for evaluation.** This companion to the [product roadmap](../roadmap.md#security-and-privacy)
records threats, trade-offs and acceptance criteria. It makes no release commitment,
audit finding or anonymity guarantee. For current behavior use the [privacy guide](../features/privacy-controls.md#exposure-by-observer),
[network reference](../network-design-reference.md) and [security policy](../../SECURITY.md).
Report concrete vulnerabilities through the [private reporting process](../../SECURITY.md#reporting-a-vulnerability).

Start with one question. **Can a group member learn the address of a message's
author even if the message arrived through another member?** The signed event
identifies its author and has no dedicated source-IP field. Its immediate sender
may be a different device. A separate discovery announcement, history exchange,
attachment download or call can still associate the author's device with an
address. Protecting a single message path leaves those other observations intact.

## Threat model and current exposure

Assume a remote participant can modify their client, retain everything they
receive and ignore display restrictions. A valid signature establishes a key's
participation. It cannot establish the operator's real identity, what software
they run or whether they will delete a copy. Distinguish an invited malicious
member from someone bypassing membership checks. This review establishes no
unauthorized join or cryptographic break.

| Observer | What they may learn today | Limit on the inference |
| --- | --- | --- |
| Observer on a reachable discovery segment | Source address, public keys, name, port and optional account certificate in signed announcements | Seeing an announcement grants no group access. An address may belong to a VPN, NAT or shared network. |
| Network observer along a connection | Endpoints, traffic timing, sizes and volume | Encrypted traffic alone does not reveal its plaintext or prove which human authored it. |
| Authenticated peer or accepted group member | Connected peer identity and address, authorized content, event authors, timing, membership and available receipts | Group membership alone grants no general private messaging, pairing or calling permission. A forwarding peer may differ from the author. |
| Removed member or lost device | Previously received content, keys and copies, possibly stale state while offline | Revocation can constrain future access. It cannot erase copies already outside local control. |
| Post office or federation participant | Immediate connection identity and address, mailbox pseudonyms, timing and size buckets. Shared federation identifiers permit correlation. | Opaque envelopes protect inner events. Custody does not establish recipient delivery. |
| Volunteer mailbox or group helper | A local mailbox sees device identifiers and activity. A group replica may already be an authorized reader. | Treat storage, group membership and live forwarding as separate grants. |
| Call participant or media intermediary | Candidate or connection addresses and traffic patterns according to the selected path. Participants receive media. | Signaling, media and offline mail use different paths. |
| Device administrator, integration or export recipient | Data exposed through the running session, granted conversations, notifications, backups or exported files | Storage encryption and UI locks cannot guarantee secrecy on a controlled endpoint. |

Evidence for the group example comes from the [event fields](../../crates/mesh-talk-protocol/src/legacy_event.rs),
[discovery announcement](../../crates/mesh-talk-protocol/src/discovery/announce.rs)
and [group distribution owner](../../crates/mesh-talk-core/src/node/channels.rs).
Small groups can send to reachable members directly. Larger groups can seed
a subset and rely on later synchronization. Neither topology guarantees address
privacy. Invisible mode suppresses public announcements while permitted traffic
and earlier observations may remain. Noise XX can also expose the responder's
static key to a handshake participant.

Track nine outcomes independently — content confidentiality, authenticity,
identity separation, address privacy, relationship privacy, activity privacy,
protection of past messages after compromise, availability and endpoint safety.
For each proposed guarantee name the observer, scope, lifetime and exceptions.
Consider colluding intermediaries separately from a single curious operator.

## Candidate requirements and acceptance evidence

P0 means evaluate before making a stronger privacy promise. P1 means include
in ongoing hardening. These are planning priorities, not vulnerability ratings.
Each **Check** describes future evidence to collect in controlled fixtures.

### 1. Discovery and address disclosure · P0

Separate finding peers, announcing presence, accepting contact, allowing direct
connections and sharing cross-network origin. Evaluate temporary discovery
aliases, rotating identifiers, network-specific visibility and route expiry.
Rotation has little value if the same announcement exposes a stable certificate.
Preserve pinned peer authentication and distinguish observed routes from identity.

**Check** — Compare public, invisible, LAN-only and offline behavior at startup,
manual lookup, interface change, sleep, reconnect and account switch. Include
IPv4, IPv6, VPNs, cached routes, bridge discovery and previously open sessions.
Record what each observer can still see. See [routed discovery](../network/routed-network-discovery.md).

### 2. Group admission, history and removal · P0

Keep owner-authorized membership and epoch rotation. Evaluate expiring,
use-limited invitations, verified identity indicators, new messages only by
default for sensitive groups, explicit history selection and optional multiple
approvals for high-impact administration. Explain which certified devices may
accept account invitations. Define how older groups migrate.

**Check** — Exercise pending, accepted, removed, re-invited and offline members,
owner transfer, stale replicas and a lost linked device. Verify selected history
and file keys stay within the intended grant. Document the exposure window
before a partitioned sender learns of a removal. After learning it, reject stale
authority for new deliveries. See [group history](../help/topics/channels.md#history-for-new-members).

### 3. Cross-context identity correlation · P0

Different nicknames can still share a device key. Evaluate distinct contact,
group, discovery and relay identities under private account and device management.
Define per-scope verification, rotation, recovery, abuse reporting and revocation
before changing signed formats. Preserve continuity within the intended scope.

**Check** — Compare two groups with overlapping members across devices and
restarts. Inspect keys, certificates, profile photos, invitations, receipts and
history exports for shared identifiers. Explain remaining correlations through
names, content, timing and network addresses.

### 4. Cryptography and identity recovery · P0

The [known limitations](../../SECURITY.md#known-limitations) include first-contact
trust, the initial private-message sending chain before a fresh responder DH
header, and retained group sender-key distributions sealed to long-term keys.
Review file manifests and delivery controls separately. Evaluate safety-number
or QR verification, signed and one-time prekeys, and group key management such
as [MLS architecture](https://www.rfc-editor.org/rfc/rfc9750.html). Account for
offline delivery, prekey exhaustion, partitions, recovery and legacy clients.

**Check** — Document which recorded data remains readable after each key is
compromised. Test fresh sessions, delayed replies, epoch changes, replay,
restoration and incompatible peers. Require independent cryptographic review
before promising stronger forward secrecy or recovery.

### 5. Post offices, volunteer mailboxes and forwarding · P0

Minimize retained connection metadata and evaluate independent, expiring relay
identifiers against federation reconciliation needs. Keep deposit, collection,
group replication and live transit permissions separate. Preserve explicit
consent, storage limits and expiry. Consider independent copies for availability
while accounting for increased metadata exposure.

**Check** — Model a helper that delays, duplicates, drops or retains a copy.
Distinguish stored, delivered and read. Test offline revocation, expiry,
failover, duplicate delivery and colluding helpers. Explain which retention
limits an untrusted host can ignore. See [relay metadata](../network/post-office-metadata-privacy.md#what-remains-visible)
and [local mailboxes](../network-design-reference.md#client-mailboxes).

### 6. Attachments and captured media · P0

[Unencrypted transfer](../help/topics/send-files.md) can expose payloads and names.
Disable it under stricter profiles. Inventory what camera capture, video,
original files, previews and exports preserve before claiming metadata removal.
Evaluate sanitized copies, neutral filenames and warnings for location, device,
author, edit history, folder paths or timestamps. Preserve originals locally.
Screenshots and voices may identify people even after metadata removal.

**Check** — Use synthetic tagged media, documents and folders. Inspect received
bytes and thumbnails. Test unsupported formats, failed sanitization, malformed
previews, bounded decompression, download consent and external resource loading.
Never send the original silently when a sanitized copy was requested.

### 7. Voice, video and screen sharing · P0

Offer automatic, trusted-direct, relay-only and disabled calling policies.
Cover invitations, ICE candidates, connectivity checks, media, meeting helpers
and renegotiation separately. Evaluate TURN capacity and availability. Ordinary
mail service cannot substitute for a media relay. Give clear capture indicators
and screen selection. Participants can retain recordings.

**Check** — Inspect candidate disclosure and actual connections for both
[direct calls](../../frontend/src/store/calls.ts) and [group voice](../../frontend/src/store/groupVoice/index.ts)
before answer, after joining, during interface changes and after relay loss.
Verify strict calls stop safely when no permitted media path exists.
See [WebRTC address handling](https://www.rfc-editor.org/rfc/rfc8828.html).

### 8. Presence, receipts and behavior · P1

Evaluate audience controls for presence, coarse or hidden last-seen times,
typing indicators, read receipts, device counts, avatars and group receipt
summaries. Separate necessary delivery acknowledgments from optional activity
signals. Hiding a panel leaves previously transmitted data available to peers.

**Check** — Compare what strangers, contacts and group members receive on the
wire, including background updates and historical sync. Verify reliable retries
and delivery still work with optional disclosures disabled.

### 9. Abuse and availability · P1

Bound connections, verification work, history requests, file bytes, disk space,
mailbox custody and media bandwidth per device and across identities. Evaluate
cooldowns, deduplication, source diversity, fair scheduling and recovery.
A [sharing declaration](../features/settings.md#declared-group-sharing) expresses willingness.
It must never confer read access, administration or quota exemptions.

**Check** — Use bounded local workloads with duplicate events, competing peers,
multiple identities and invalid inputs. Measure legitimate wait time, CPU,
memory, disk and bandwidth. Confirm cancellation releases reservations and idle
work returns to baseline. Coordinate with [contribution incentives](../roadmap.md#contribution-incentives-and-resource-priority).

### 10. Local devices, backups and diagnostics · P1

Evaluate protected startup, lock-time key and cache release, notification
redaction, conditional clipboard expiry, temporary file cleanup and retention.
Distinguish restoring an account from revoking a lost device. Review raw logs,
support summaries, browser review over HTTP, external exports and cloud backup
metadata separately. Explain limits on managed devices.

**Check** — Test packaged builds through lock, logout, crash, account switch,
restore and update. Inspect synthetic sensitive fields in notifications, logs,
temporary files and exports. Check older backups independently of local deletion.
See [privacy controls](../features/privacy-controls.md) and [backup recovery](../features/backup-recovery.md).

### 11. Agents, MCP, bots and local APIs · P0

Treat messages, documents and web content as untrusted input. They cannot grant
tools permission or expand conversation scope. Evaluate separate read, send,
download and administration grants, expiry, explicit confirmation, reviewable
activity and restrictions on forwarding sensitive content to external models.
Explain that an authorized recipient can still make independent copies.

**Check** — Use harmless fixtures containing embedded instructions. Verify
cross-conversation isolation, revocation during queued work, lock, account
replacement and denied external disclosure. See [integration grants](../features/bot-integrations.md).

### 12. Software integrity and updates · P1

Maintain release verification, dependency review and decoder testing. Evaluate
rollback resistance, minimum safe protocol versions, reproducible builds,
signing-key recovery, security notices and limits on third-party packs.
A signed installer cannot attest the behavior of a remote member.

**Check** — Cover invalid signatures, revoked keys, interrupted upgrades,
incompatible peers, recovery without silent downgrade and malformed
[customization packs](../features/customization-packs.md). Coordinate with [updates](../updates.md).

## Proposed privacy settings and route policy

Keep serverless LAN use available. Start with three candidate presets and a
custom option. Keep anonymity as a research question until specific guarantees
can be demonstrated. Reconcile these proposals with [existing device presets](../features/privacy-controls.md)
before introducing overlapping controls.

| Candidate | Discovery and presence | Direct connections | Identity and content |
| --- | --- | --- | --- |
| Standard | Retain ordinary user choices | Automatic within permissions | Existing identities, encrypted files by default, explicit public-file choice |
| Private | Restrict audience and activity detail | Verified contacts only, optional stricter group policy | No clear file transfers, restricted integrations, optional scoped aliases |
| Strict | Suppress public announcements and optional presence | Only approved intermediaries for covered traffic, including calls | Require encrypted attachments, disable external access by default, evaluate isolated group identities |
| Anonymity research | Minimize stable discovery identifiers | Evaluate independent intermediaries and traffic protection | Study unlinkable membership, metadata correlation and abuse controls |

A trusted work LAN might prioritize direct delivery. A temporary group of
strangers might require intermediaries. Describe exposure before joining.
Allow a group to require stricter behavior without expanding a member's local
permissions. Show the effective rule, its source and any unavailable features.
Previously disclosed identifiers and independent activity in other contexts
can still link a participant.

Organize settings around who can find or contact me, who can connect directly,
message and call protection, identities and linked devices, local data and
external access. Keep volunteering resources under Network assistance. A grant
to help someone must remain subordinate to privacy and service permissions.

### Route decisions

1. Intersect device, contact, group and service restrictions with normal
   authentication and authorization. Remove forbidden routes **before** probing,
   dialing, responding or advertising candidates. Apply restrictions to inbound
   and outbound work. Reject incompatible requirements with an explanation.
2. Rank remaining routes by automatic, direct-preferred or relay-preferred
   behavior. Trusted-direct permits direct connections only with verified peers.
   Relay-only excludes direct participant connections even during failure.
   Offline excludes network activity. LAN-only restricts network scope and can
   still expose addresses to local peers.
3. Recheck on policy changes, queued retries, resume, network changes and
   upgrades. Stop incompatible sessions and prevent reuse of cached routes.
   If no permitted path remains, show why, offer retry or cancellation and
   preserve any permitted pending work within its existing lifetime. Never
   silently relax a restriction for compatibility or delivery speed.

**Coverage** — Test discovery, invitations, group controls, private and group
messages, history repair, avatars, profiles, thumbnails, original attachments,
range requests, receipts, linked-device sync, helper traffic, call signaling
and media. Include background retries and old clients. A successful relay
message followed by a direct thumbnail fetch fails strict acceptance.

**Trade-offs** — Direct paths minimize infrastructure needs. A single relay
can shield an address from the other participant on that path while observing
connections itself. More intermediaries can increase latency, energy use,
failure modes and exposure to collusion. A peer acting as the relay may itself
be the observer of concern. Define permitted operators and role overlap before
offering a strict group. Measure latency, relay capacity and offline recovery.
See [IETF privacy considerations](https://www.rfc-editor.org/rfc/rfc6973.html).

## Suggested sequence and open decisions

| Stage | Work to consider | Evidence before advancing |
| --- | --- | --- |
| 1. Establish the baseline | Map connections and data fields by observer, unify policy decisions, review defaults, files, receipts, logs and integrations | Reproducible exposure matrix for current clients and explicit compatibility gaps |
| 2. Enforce restricted paths | Evaluate personal direct-connection bans, strict groups, separate media relays, revocation and resource budgets | Controlled multi-device observations across failures, reconnects and mixed versions, including absence of forbidden attempts |
| 3. Isolate identities and keys | Prototype scoped identities, verification, key rotation, recovery and group protocol upgrades | Migration and rollback tests, compromise analysis and independent protocol review |
| 4. Research anonymity | Study independent relays, timing and size protection, private membership and fair abuse controls | Explicit observer and collusion assumptions, measured privacy gains and costs, independent assessment |

Decide first whether a personal ban covers linked devices, whether a group can
require independent relays, and whether a member may also serve as an approved
relay. Then decide which identifiers must remain stable for trust and recovery.
Do not promise strict group behavior from older or modified participants that
cannot enforce it. State exactly what the local device can guarantee.

## Review checklist for future features

For each change, record the affected paths, observer, owner, evidence and
remaining limitations. Update the owning contract and tests when adopted.

- Who can read the content, and who authenticates its author?
- Which account, device or group identifiers are visible across contexts?
- Which addresses can each party see, including during connection setup?
- Who can infer relationships, presence, timing or activity volume?
- What does each helper store, for how long, and what proves delivery?
- What happens after withdrawal, removal, expiry or a disconnected peer's return?
- Which guarantees survive a modified client, colluding helpers or a lost device?
- What remains recoverable after later key compromise or backup restoration?
- What happens when the required protected path is unavailable?
- How are restrictions enforced on background work, legacy peers and new transports?
- What are the resource limits, cleanup behavior and user-visible failure states?
- What evidence supports the product wording, and what remains unverified?
