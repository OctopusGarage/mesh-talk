# Product roadmap

This roadmap tracks product work still to be developed or evaluated. Current
features and their operating contracts are documented in the
[documentation hub](README.md).

## Security and privacy

Use the [security and privacy requirements](requirements/security-requirements.md) to
evaluate address exposure to group members, relay-only delivery across all
paths, and separate identities for different groups. Start by measuring what
each observer can learn during discovery, messaging, file recovery and calls.
Preserve serverless LAN use and define failure behavior before offering
stricter modes. Anonymity remains a research goal.

## Network assistance and discovery follow-up

Build on the [device controls](features/settings.md#network-preferences-and-effective-behavior).
The desktop shows session uploads by type and offers a one-hour tray pause.
Validate sleep and resume on all supported operating systems and distinguish
currently active routes from cumulative uploads. Consider daily upload limits once
all transfer paths can charge the same device budget, including retries and
concurrent file transfers. Evaluate power and background restrictions for
each supported platform.

Evaluate separate controls for finding peers and announcing this device.
A strict LAN-only or offline mode needs enforcement across manual addresses,
existing connections, routed networks, post offices and call transports.
Test those paths on multiple interfaces before promising isolation.

### Extend client mailboxes

Build on [LAN private delivery](network-design-reference.md#client-mailboxes).
Desktop settings show the last verified outgoing grant and confirmed deposit
separately from delivery. Evaluate per-message custody details and expiry.
Evaluate encrypted attachments with explicit size and metering controls,
resumable transfers and independent recipient consent. Keep live forwarding
and scoped announcements separate from durable storage. Before enabling
cross-network or multi-hop carriage, define loop suppression, hop and byte
budgets, revocation and traffic disclosure. Require separate linked-device
authorization for asynchronous account sync. Never infer these grants from
volunteering local storage.

## Desktop UI technology and native experience

**Status:** Deferred. Resume with a baseline for the current desktop app.

Evaluate the reported WebView memory use and loading feel on macOS, Windows
and Linux. Web is an optional comparison. Keep three options open: tune the
existing Tauri UI, add another client backed by the shared core, or migrate.

The [shared runtime design](architecture/shared-runtime-design.md#implementation-sequence-and-release-gates)
starts by extracting UI-independent Rust application code in the current
process. A GPUI prototype can test that boundary before a framework decision.

- **Baseline:** Use equivalent release builds, data and workflows. Measure
  usable startup, process-tree memory, idle CPU and energy, and responsiveness
  during navigation, long conversation scrolling and media use. Attribute
  costs across the host, renderer, loading and core work.
- **Native experience:** Verify Chinese IME, keyboard and accessibility,
  window scaling, tray, notifications, attachments and calling behavior.
- **Candidate review:** Verify GPUI, GPUI Kit, Slint, Iced and Rune against
  their current primary sources. Compare platform support, rendering model,
  licensing, packaging and update compatibility, and maintenance costs.
- **Acceptance:** Produce a reproducible baseline and a recommendation based
  on equivalent workflows. Prototype only when it can resolve a specific
  decision. A second UI or migration needs a feature-parity and coexistence plan.

## Cross-network forum sharing

**Status:** Future product design. Define the audience, explicit sharing
consent and eligible sources for cross-network exchange in Mesh Forum. Decide
how retained copies expire and what happens when an author withdraws a post.
Use two isolated LANs to verify sharing, deduplication, reconnect and withdrawal.

**Open question: Contributor-provided cloud storage.** Explore whether users
can opt in to contribute cloud storage as a forum sync node, and whether other
participants can discover and use those nodes to catch up after leaving their
original network. Define who can publish a node, which content it may store and
serve, and how consent, access, expiry and withdrawal apply to retained copies.
Test catch-up from a different network while the original peer is unavailable
and an authorized contributed node still has the content.

## External Rust SDK acceptance

**Status:** Deferred validation. Use a representative Mesh Forum workflow to
verify the supported Mesh Foundation package configuration. Cover authenticated
exchange, interrupted transfer and recovery. Record integration friction,
latency and resource use. Cross-language bindings are a later decision.

## On-demand plugins and an application marketplace

**Status:** Deferred product requirement. Let users install and update optional
features independently while keeping the chat download small. Start with the
[plugin requirements and acceptance criteria](requirements/plugin-requirements.md).
Measure savings after including the host runtime and test interoperability
with peers that lack a plugin. Coordinate the App SDK with the
[replaceable client proposal](#replaceable-clients-and-community-marketplace).

## Replaceable clients and community marketplace

**Status:** Future product design. See the
[independent background service and multi-client requirements](requirements/background-service-requirements.md)
for priorities and acceptance scenarios. Let users quit the desktop client
while communication and approved tasks continue, or run a headless service
for terminal clients and AI agents. Developers should be able to connect a
custom client to that service or embed the engine in a standalone app.

The [target architecture and staged implementation](architecture/shared-runtime-design.md)
propose one runtime owner per local device profile. Authorized interfaces can
run together and leave approved work running after they exit. Independent
projects can ship the same UI alone or bundled with the official runtime.
The design covers installation, upgrades, permissions and the checks required
before enabling shared profiles across clients.

For a future community marketplace, define how authors contribute custom
clients and how those clients are reviewed and distributed.

## Third-party messaging clients and bridges

**Status:** Future product design. Let users receive and reply to selected
Mesh Talk conversations from apps they already use, such as Feishu or
Telegram. A self-hosted bridge could use an authorized same-account node
or run as a linked device with access to LAN or public post offices.
See [personal messaging bridge requirements](requirements/messaging-bridge-requirements.md)
for deployment options, disclosure controls and acceptance scenarios.

## Forum post and comment forwarding

**Status:** Future work after the [cross-network sharing rules](#cross-network-forum-sharing).
Define forwarding permission, provenance and withdrawal behavior. Set a
bounded comment selection and retention policy before choosing an algorithm.

## Forum starter content

**Status:** Future product design. Consider including a small set of posts
about mathematics and logic by default, so new readers can find something to
read and discuss on their first visit. Decide who curates the posts, how they
are attributed, and whether they appear as optional starter content or as
ordinary forum posts.

## Contact trust endorsements

**Status:** Future exploration. Define what an endorsement attests to, who can
see it, and how revocation works without publishing a private contact graph.
Any effect on contact admission requires an explicit product decision.

## Personal feed, profile and sharing

**Status:** Deferred. Revisit audience and delivery rules before implementation.

The personal feed helps people share updates with selected contacts. The [forum](#cross-network-forum-sharing) centers on topics and community discussion.

- **Per-post audience:** The publisher selects the contacts who can see each
  post. Posts are private by default.
- **Profile visibility:** The publisher configures their profile's audience
  independently. Profile access does not grant access to individual posts.
- **Open decisions:** Define how posts reach offline contacts, how audience
  changes and withdrawal work, and whether replies or forwarding are supported.
  Define retention for personal posts independently of forum retention.
- **Acceptance to define:** Verify that an omitted contact cannot read a post
  through the profile or synchronization paths, and that delivery and withdrawal
  states reflect what recipients can still access.

## Shared clients and post offices

Follow the [shared architecture and implementation checkpoints](architecture/shared-client-office-architecture.md).
Remove office dependencies on PWA internals, migrate the browser to TypeScript
and portable Rust, then converge LAN and public office decisions across native
and Worker deployments. Add duplex WSS, outbound bridging, live signaling,
push and cross-device credential recovery in stages. Use fresh installations
and the current protocol across all release targets.

## Native Android client

The [internal ARM64 APK](architecture/android-client-design.md#build-the-rust-library-into-the-apk)
supports independent LAN chat, local user switching, native device linking,
[changing a device’s account](architecture/android-client-design.md#change-the-account-of-one-local-user),
[device sync controls](architecture/android-client-design.md#manage-linked-devices),
[two-step verification](architecture/android-client-design.md#manage-two-step-verification),
[local biometric sign-in](architecture/android-client-design.md#unlock-with-biometrics-on-one-phone)
and [profile, language and theme editing](architecture/android-client-design.md#edit-a-profile-and-choose-appearance).
The [Android design](architecture/android-client-design.md#product-boundary)
targets desktop feature parity with native mobile interactions.

1. **One account across native devices.** Qualify [device loss recovery](architecture/android-client-design.md#device-loss).
   Qualify biometric sign-in on hardware, upgrades, authenticator setup, profile and preference
   sync, account replacement, linking in both directions,
   per-device progress, category-specific catch-up and Message Yourself.
   Prove [independent operation and catch-up](requirements/android-client-readiness.md#native-account-acceptance)
   before the first user-facing release.
2. **Everyday conversations.** Qualify [paged history and reply navigation](architecture/android-client-design.md#browse-conversations-and-follow-replies)
   alongside draft previews, recent activity, in-chat search and offline
   send recovery, unread state, private-chat search and
   [text Favorites](architecture/android-client-design.md#save-and-browse-favorites)
   on phones. Check [reactions and recall](architecture/android-client-design.md#react-to-a-message-and-recall-a-sent-text)
   and [private nicknames and pins](architecture/android-client-design.md#name-and-pin-a-contact)
   across devices. Qualify [group conversations](requirements/android-client-readiness.md#group-conversations),
   including authority loss during catch-up, unread state and group search.
   Verify [individual and merged text forwarding](architecture/android-client-design.md#forward-selected-text)
   and [temporary chats](architecture/android-client-design.md#start-and-end-temporary-chats).
   Qualify [photo and file transfer](architecture/android-client-design.md#send-and-save-attachments)
   with Android document providers and single-file forwarding. Check
   [voice capture and playback](architecture/android-client-design.md#record-and-play-voice-messages)
   on hardware and across desktop codecs. Validate
   [foreground notifications](architecture/android-client-design.md#private-message-notifications),
   network changes and offline recovery. Qualify consented wake behavior separately.
3. **Wider connectivity and media.** Qualify [routed chat](architecture/android-client-design.md#beyond-one-lan)
   and the [post-office client](architecture/android-client-design.md#use-a-post-office)
   on separate physical networks. Qualify [single-file recovery](architecture/android-client-design.md#back-up-and-restore-a-phone)
   in both directions with desktop. Qualify [direct voice and video calls](requirements/android-client-readiness.md#direct-voice-and-video-calls)
   across a desktop and two phones on the same LAN.

Run [physical phone, responsiveness and distribution checks](requirements/android-client-readiness.md)
throughout. Keep unverified features out of the published capability list.

## Mobile PWA and paired communication nodes

**Status:** Development preview on Cloudflare. The paired desktop sends
ordinary account messages. The interoperability fixture uses the current
native binary for both peers. Physical mobile and desktop UI acceptance
remains separate. The first milestone
covers phone enrollment through a same-account node, two-way text DMs, offline
queueing and optional post-office custody. See the [pairing steps](help/topics/link-devices.md#pair-a-phone-with-the-browser-gateway-preview)
and [public office setup](network/post-office-federation.md). The development PWA uses
the same production office as the public shell. Use `make pwa-dev-deploy`
for the Cloudflare prerelease site. Both sites share the same application
code. The development installation uses the Mesh Talk Dev label and a
[DEV tile](decisions.md#test-the-mobile-pwa-on-cloudflare-before-opening-its-integration-pr).
Keep the existing development origin
stable. Verify the installed Safari app in its default configuration before release.

Publish the installable shell at `/mesh-talk/pwa/` on a stable HTTPS origin per
channel. Switching origins requires separate enrollment. A hosting provider
does not determine the channel or the messaging route. Cache the shell for
offline launch and review who can publish scripts on the entire origin.

After PC-to-PC control, evaluate the [PWA as a remote controller](requirements/remote-control-requirements.md#later-pwa-controller).
Phone pairing and messaging grants do not authorize remote desktop access.

### Device identity and HTTPS access

An authorized account device approves the phone as a linked device with its
own keys. The [account messaging grant](decisions.md#one-phone-enrollment-across-same-account-desktops)
follows the phone across enabled desktops. A one-time invitation identifies
the first node and endpoint. Verify the node on reconnect, protect local keys, and
support re-linking and revoking the lost device after browser storage loss.

Use one HTTPS interface for capability discovery, authenticated submission,
incremental retrieval and receipts. Support cross-origin requests from the
PWA origin. Choose automatically among authorized bindings for each operation. Respect
the user's public-network consent. A manual preference is optional.

| Entry point | Reachability and responsibilities |
| --- | --- |
| Same-account desktop | Connect by LAN DNS without UDP discovery. Forward to reachable mesh peers while the desktop is online. |
| Reachable post office | Enable browser access explicitly. Accept opaque mail under the existing custody policy while the user's desktop is offline. |
| Cloudflare public post office | Provide a stable public HTTPS endpoint, an independent node identity and a durable mailbox. Accept custody while the user's devices and native peers are offline, then exchange mail when a permitted route returns. |

### Interchangeable phone access nodes

**Partial.** The paired computer supplies verified contacts and avatar revisions.
The phone can replicate encrypted snapshots through approved offices and
renew foreground leases outside chat. See [limits and scope](network/post-office-federation.md#phone-directory-replicas).
Enabled desktop gateways share the signed phone grant. Incremental contact subscriptions remain open. A public office can accept
mail independently. Approved offices exchange public announcements without a
per-viewer mail grant. Public custody still needs explicit account bridges for
LAN transfer. See the [proposed authorization model](architecture/shared-client-office-architecture.md#proposed-authorization-for-federated-delivery).
The [contact and presence proposal](architecture/shared-client-office-architecture.md#proposed-contact-and-presence-parity)
describes independent public operation, privacy boundaries and acceptance.

Offer the same phone operations through the paired computer, LAN offices
and self-hosted public offices. Discover versioned capabilities after verifying
the node. Intersect them with grants, network policy, freshness and reachability.
Choose a healthy path per operation, reuse it while healthy and retry another
eligible path on failure. A denial must never expand access. Never infer a
feature from a hostname, hosting vendor or successful health check.

- Reuse account DM submission, receipts, incremental retrieval and encrypted
  sent-history copies. A receipt from another path settles the same event.
  Recover missing copies when a disconnected node returns.
- Replicate a versioned, account-encrypted contact snapshot and signed changes
  including removals. A mailbox grant alone cannot read the contact list.
  Keep offline contacts. Verify account profile revisions at the endpoint,
  fetch only changed visible avatar blobs by digest and retain the last
  verified version on failure. Offices store opaque copies. Do not expose a
  global address book or let a device label overwrite the account profile.
- Give each foreground unlocked phone a short-lived signed device lease,
  including while viewing the inbox, contacts or settings. Renew independently
  of the selected chat. Coalesce renewals across tabs and relay through
  authorized directories without extending the original expiry. Bound presence
  work by active bindings, never one heartbeat per contact. Combine valid
  observations by account on phones and desktops. A phone alone counts as
  online. Expire devices independently and reject revoked or replayed leases.
  Missing directory coverage means unknown. Mailbox access, background push
  and last-seen contact data are not proof of online presence.
- Subscribe to scoped changes while visible. On resume, reconnect or a
  missed signal, compare versions before fetching deltas. Keep independent
  cursors per source and avoid periodic full-list scans and avatar downloads.
- Keep account enrollment and device revocation under account authority.
  Bind background Web Push separately to an authorized push-capable public
  office for this release. Forward opaque wake signals to it after durable
  changes even when chat uses a LAN path. Switching the chat route must not
  move the subscription or require a second grant. Failure of the push
  service must leave foreground chat operational.

Verify each node alone after provisioning and replication, then switch paths
mid-message. Stop the paired PC, leave only the phone inbox open and verify
peer-visible presence, contact changes, avatar replacement and two-way chat.
Repeat with two linked devices, suspended and revoked phones, stale replicas,
out-of-order updates and interrupted bridges. Check unknown versus offline,
no duplicates, bounded idle traffic and unchanged notification consent.

### Delivery to desktop recipients

The phone chooses an account from its paired account's contacts. Live device
announcements can help the native node choose a route. Losing an announcement
must not remove a conversation.
Keep browser authentication and HTTP at the chosen entry node.

For the same-account desktop, reuse native account DM enqueue, delivery,
receipts and authorized conversation history. Bind a stable phone request ID
to the logical message across retries and lost responses. The trusted paired
desktop is an endpoint of its own account. Never grant this role to an office.
Both LAN and public offices retain opaque mail. An office must support custody
without the sender's desktop. Test delivery through an existing native mailbox
with that desktop still off, separately from delayed forwarding on its return.

Verify one phone message in the ordinary account conversation, a reply from
the standard composer and retry without duplicates. The recipient uses the
current desktop binary and has no phone pairing grant. Distinguish custody
from delivery.

### Public service and custody

Deploy the Cloudflare service independently. Reuse the existing [post-office
contracts](network/post-office-federation.md) for envelopes, deduplication, retention,
capacity and receipts. Add per-account admission and quotas, revocable device
credentials and rate limits. Revoking one account must terminate its active
access while other accounts continue operating. Clients retain authority over
conversation membership and content keys.

Define a bidirectional path to native peers, including which side initiates
the connection and how it resumes. The proposed first path lets an external
contact deposit mail through a trusted native post office. Direct deposit by
unregistered contacts and retention after account revocation remain open.
Evaluate a Rust service reusing the existing storage implementation and a
Workers/Durable Objects backend against the same custody and restart tests.
A tunnel to a user's desktop alone cannot provide independent cloud custody.

Persist outgoing events on the phone before submission. Retry the same event
ID across bindings, deduplicate received events and keep a cursor per gateway.
A fallback gateway can return only mail it has obtained. Show local queueing,
durable post-office custody and authenticated recipient delivery separately.
Resume foreground sync after suspension. Consider lock-screen push separately.

### Independent sent history for linked devices

The phone can now publish new sent texts to its paired computer through
a [separately granted mailbox](network/post-office-federation.md#paired-computer-history).
Other linked computers use native account sync after that computer imports.
Direct publication remains the fallback for deployments without this grant.
Extend independent retrieval to additional certified devices and verifiable
contact repair. Each signed, encrypted account copy must preserve the same
logical ID, conversation, original time and retention rules. Only certified
devices allowed to sync history may open it. Use the existing account sync
and mailbox mechanisms. Keep the roster and content out of office metadata.
Track contact custody, recipient delivery and history import independently.
A history failure must never retry the contact send or claim a successful import.

Use a scoped mailbox change notification after durable deposit. Treat online
presence as a wake hint only. On reconnect or a missed notification, resume
from each device's durable cursor with bounded pages and quotas. Validate
membership, revocation, history policy, expiration and suppressions at import.
Acknowledge only after commit. Deduplicate across LAN and public offices,
direct phone repair and native sibling sync. A contact may return an original
verifiable encrypted copy for repair, never author our sent history from text.

Test with the phone terminated after both deposits and the paired PC offline.
Reconnect two eligible devices separately. Require one outgoing row per device
and one delivery to the contact, including after a lost acknowledgement,
replayed notifications and office restart. Reject revoked devices and forged
copies. Verify no idle history polling and no resurrection of deleted messages.

### Feasibility and acceptance

1. Install on a physical iPhone and Android phone. Verify LAN DNS (including
   the proposed `.local` setup), certificate trust, local-network permission
   denial and recovery, and record the household setup steps. Exchange DMs
   with a second desktop before and after a gateway IP change without
   rescanning. Repeat with cached assets and no internet connection.
2. With the recipient's desktop off and phone offline, deposit a DM from a
   native sender. Restart the cloud node after it confirms custody. Retrieve
   and decrypt the DM on cellular with an existing VPN and no additional
   overlay. Verify the sender receives the recipient receipt and test a reply.
3. Lose the submission response, switch gateways and retry. Verify one visible
   message. Suspend and resume the phone, exercise quota exhaustion, and
   revoke one of two active accounts while the other still exchanges messages.
4. Measure phone startup, memory, idle requests and catch-up traffic, plus
   cloud idle and storage costs before selecting a runtime or push mechanism.

The browser node and WebRTC gateway prototype at `1cd7e78e` records
IP-dependent bootstrap, unverified gateway identity and plaintext session
password persistence. Its LAN roster check leaves two-way physical-phone DM
delivery unverified.

## Built-in Tailscale for cross-network connectivity

**Status:** Deferred.

Let users opt in to linking two devices on different networks by QR code or
pairing link, without installing a VPN or creating a Tailscale account.
After sign-in, linked devices should reconnect automatically and sync messages.
Prefer a direct connection and fall back to an encrypted relay when needed.

Evaluate [Tailcat](https://github.com/tailscale/tailcat) as used by
[Rex Pairing](https://www.superlogical.com/rex/docs/security/privacy).
Keep device authorization in Mesh Talk. Verify delivery with a recipient
receipt even when direct connections are blocked, and confirm that revoked
devices cannot reconnect.

## Group voice quality, automatic selection and capacity

**Proposed work.** Keep [group voice](help/topics/calls.md#group-voice-meetings)
one click away. Retain WebRTC for small calls and older clients, and develop
distributed audio for larger groups. Keep the one-call override available.

1. **Evaluate Opus for distributed audio first.** Compare Opus with the
   current 8 kHz G.711 PCMU codec using the same speech, devices and network
   conditions. Include blind listening tests, constrained uplinks, packet loss
   and jitter. Measure speech clarity, audio gaps, end-to-end delay, bandwidth
   and CPU per device. Define acceptance thresholds from repeated baseline
   runs. Verify codec negotiation and fallback with existing clients before
   changing the default.
2. **Improve automatic selection.** At call start, consider client capabilities,
   expected attendance, available relays and recent network quality. Test large
   groups with few callers, mixed versions and unreachable relays. Compare
   expected and actual attendance, join success and time to first audio against
   today's reachable-device rule. Keep the selected mode fixed after invitations
   go out. Explain how to retry when a participant cannot join.
3. **Validate larger calls in stages.** Establish an eight-device baseline on
   real hardware, then evaluate 16 devices and, if successful, 32. Verify every
   speaker reaches every other participant on LAN and across sites. Measure
   endpoint and relay CPU, memory, bandwidth and playback gaps during joins,
   departures and relay failure. Preserve encryption, forwarding consent and
   the [distributed audio resource limits](performance-requirements.md#distributed-group-audio).
   Confirm capture and relay resources return to idle. Raise each limit only
   after that size meets the agreed quality and resource thresholds.

## Calls and file transfers on shared networks

**Status:** Long-term evaluation. Start by measuring whether a large transfer
on a shared uplink disrupts a call or delays chat. Preserve the separate
[delivery requirements](architecture/communication-channels.md#choose-by-delivery-requirements)
for messages, attachments, signaling and live media.

1. **Establish a baseline.** Run a call alone, a large attachment alone, then
   both with interactive chat and background sync. Start each workload first
   in separate runs. Cover direct LAN and cross-site routes, constrained
   uplinks, loss, jitter and a mid-transfer disconnect. Record the actual
   signaling, media and file routes separately. Compare p95 ringing and chat
   receipt latency, audio gaps, video freezes, file throughput, verified
   completion time and bytes retransmitted after recovery. Set regression
   limits from repeated runs before tuning.
2. **Protect interactive traffic under contention.** If the baseline shows
   interference, test limiting bulk work at the sender or relay that owns the
   congested queue. Bound queued bytes and wait time. Keep call controls and
   audio responsive, adapt video load and reserve progress for files and
   background sync. Verify that transfers recover throughput after hangup,
   resume missing chunks after reconnect and produce the original digest.
3. **Share route observations selectively.** Reuse fresh reachability,
   latency, loss and throughput measurements where paths overlap. Scope them
   to the endpoint, transport and network, expire stale samples and recheck
   authorization on every switch. Compare a fast high-delay route with a
   slower low-delay route. Test link changes and relay failure for repeated
   switching, playback gaps and lost file progress.
4. **Measure distribution across sites.** Add listeners and file recipients
   at one remote site. Count upstream bytes, relay CPU, memory and storage.
   Preserve [one upstream audio subscription per site and track](performance-requirements.md#distributed-group-audio).
   Evaluate reuse of retained file chunks only for authorized recipients.
   Test membership removal, forwarding consent withdrawal and relay restart.
   Live media must leave no replay queue. File custody must retain its expiry
   and access rules.
5. **Evaluate transport changes only for a measured gap.** Compare a bounded
   QUIC or WebRTC data channel prototype with the current path on the same
   workload. Include blocked UDP, older peers, offline custody, restart,
   fallback and desktop and headless resource costs. Recommend adoption only
   with a reproducible gain and a compatible rollback path.

For each experiment record topology, build, sample duration and remaining
gaps. Check startup, idle and return to idle against the
[performance requirements](performance-requirements.md#apply-to-every-feature).
After teardown, verify that capture, route probes, queues and relay leases
are released when their owners have no remaining work.

### Preview before full transfer and playback while downloading

The [partial media path](architecture/attachment-transfer.md#preview-an-incomplete-attachment)
supports direct author thumbnails and seekable video reads from signed chunks.
The remaining acceptance work covers native decoders and physical networks. Measure time to first recognizable image and first playable
frame separately from verified export. Include cold history, remount, a slow
sender, and a recipient with no local copy.

- **Early preview.** Compare the direct author thumbnail and decoder first
  frame against a separately generated video poster on cold history. Honor acceptance, expiry, recall and membership changes
  independently of whether the original finishes. Exclude protected content.
  Preserve file-card fallback for older clients. Show that a rejected,
  substituted or stale preview never becomes visible or marks delivery.
- **Playback while downloading.** Exercise the authenticated range reader
  in each native WebView with real seekable formats. Bound retained bytes, concurrent reads and speculative
  traffic. Test late metadata, seek, cancellation, source loss and restart.
  Playable ranges cannot certify a complete file. Verify the final export
  against the original digest and retire all readers on lock or withdrawal.
- **Multiple sites.** Compare one original sender with authorized replicas
  across two sites. Measure duplicate ranges, upstream bytes and listener
  fairness. Verify recovery after one source leaves and that a withdrawn
  grant stops new reads. Keep saved-file fallback for unsupported codecs.

## Remote computer control

**Status:** Experimental viewing supports one-time approval and
[pre-authorized viewing](requirements/remote-control-requirements.md#prepare-a-computer-before-leaving)
between linked desktops. [Experimental Mac and Windows control](requirements/remote-control-requirements.md#experimental-desktop-input)
adds explicit keyboard and pointer permission for one display per visit.
A macOS, Windows or Linux desktop can request control of a linked Mac or Windows PC.
Linux hosts remain view-only.
Physical LAN and cross-network acceptance remain open. Require explicit host authorization,
visible session state and immediate local stop. Let the owner approve a
specific PC before leaving home and reconnect without local confirmation.

Desktop users can select a [trusted STUN and TURN issuer](network/post-office-federation.md#one-to-one-call-deployment).
Verify mapped direct paths and automatic TURN selection across independent
public networks. The [Linux installer](post-office-release.md#linux-office-with-coturn)
provisions both services. Desktop setup can consult two trusted offices.
The foreground viewer can recover from up to three interruptions with
fresh authorization after each established visit. The initial media route
sets the requested video budget. Prepared access supports adjustable grant
and visit limits and explicit text exchange during control. Picker grants end
when capture stops. [Saved access and monitor switching](requirements/remote-control-requirements.md#saved-access-and-monitor-switching)
use a separate local policy with fresh native capture on macOS 14+ and Windows.
Physical restart and mixed-DPI acceptance remain open. The native host honors
local access windows and keep-awake settings. Best-effort scheduled wake
is Linux-only. Linux host input remains a separate capability.

The experimental desktop path uses direct or native post-office signaling and
can use TURN for media. The dual-NAT fixture covers media across isolated
gateways. Real public dual-NAT acceptance remains outstanding outside this
implementation milestone. Track Cloudflare public-office signaling, optional
[built-in Tailscale](#built-in-tailscale-for-cross-network-connectivity) and
the [PWA controller](requirements/remote-control-requirements.md#later-pwa-controller) as
separate routes and clients with their own acceptance evidence.

## Decentralized shared storage for groups

[Group files](features/mesh-drive.md#group-files) supports explicit replication between
members. A current member can retain and serve a separate copy while the
uploader is offline. A unified cross-host catalog, coordinated deletion
and delegated group hosting without a member device remain open.

## Music playback on Mesh Drive

**Status:** Proposed optional application. Start with offline desktop playback
of local and personal Drive files. Add streaming from authorized devices,
explicit offline saves and shared playlists in later stages. Use Music to
validate [independent installation](requirements/plugin-requirements.md) while keeping
chat usable without the player. See the [Mesh Music requirements and
acceptance scenarios](requirements/music-player-requirements.md).

## Private Markdown notes across linked devices

**Status:** [Desktop implementation](architecture/multi-device-sync-design.md#desktop-private-notes)
with offline Markdown editing, search, preview, pinning, trash, import and
export, linked-device conflict handling and explicit text snapshots.
Validate native file downloads, restart and recovery on physical desktops.
Mobile editing, larger collections and marker reclamation remain open.
Live sharing would require separate recipient access and revocation rules.

## Contribution incentives and resource priority

The [first version](features/settings.md#declared-group-sharing) trusts the latest
explicit sharing choice in each group. A member can declare willingness and
provide no service. Keep this distinction visible and preserve saved choices
when introducing stronger evidence. No contribution history is collected.

### Future experiment with verified help

Run a small opt-in experiment on **cached group attachments only**. Compare
normal scheduling with **Prefer recent helpers in this group**. Keep the
default unchanged. Never upgrade a self-declaration to verified history.
Explain that the preference applies only when multiple eligible requests
compete for upload capacity on this device.

- First reproduce contention in a local test with a provider, a recent helper
  and a newcomer. Confirm the serving path can choose between pending requests
  before allocating the next bounded transfer. An allow/deny check alone cannot
  prioritize work. If no queue forms, retain normal service and defer the UI.
- For the pilot, remember one verified contribution per authenticated device
  and group in a bounded, session-only set. A qualifying device supplied a
  previously missing, verified range of another author's attachment that
  this device requested. The message announcing the attachment is insufficient.
  No extra weight for repeated transfers. Discard evidence on opt-out, group
  exit, sign-out or restart. Do not backfill from chat history.
- Try one extra turn for a recent helper, then serve the oldest ordinary
  request if one is waiting. Never delay a lone request, preempt a transfer
  or reject an eligible newcomer. Use comparable byte budgets per turn.
- Ship the preference only if the same workload shows lower helper wait time,
  bounded newcomer waits and no extra idle traffic. Cover duplicate requests,
  concurrent sources, cancellation, account changes and a lying client claiming
  to share without supplying data. Keep the pilot local to the existing protocol.

### Future scheduling and admission options

Under [Network assistance](features/settings.md#network-preferences-and-effective-behavior),
evaluate a separate preference for verified help on this device. Apply it to optional
outgoing assistance. Preserve the master switch, service permissions, membership,
privacy, network cost and capacity checks. Denied requests stay denied.
Evaluate the authenticated requester at the provider, never a name in a request.

| Choice | Admission and scheduling |
| --- | --- |
| All eligible peers (default) | Preserve normal service and collect no new contribution history. |
| Prefer verified contributors | When busy, give recent contributors more turns. Keep a minimum share for others and lend unused capacity to either queue. |
| Verified contributors only | Require recent local evidence even when idle. Explain the risk of mutual exclusion before enabling. Allow explicit named exceptions without marking them verified. |

After the pilot, evaluate scheduling across accounts. Compare the pilot with
three preferred turns then one ordinary turn, with rotation within each
queue and a maximum wait under load.
New peers and older clients start as unknown. Two strict peers with no history
cannot bootstrap each other. Offer a deliberate exception or a switch to
preference mode. Never silently relax strict mode or penalize a declined request.

### What counts as help

Start with direct reciprocity. If Carol supplied Alice a missing authenticated
chunk from Bob's file, Alice may prefer Carol when Carol asks for help.
Dave cannot infer that contribution just because Carol says she helped Alice.
Use the same service and group initially. Show the scope in the setting.
Treat cross-service recognition and trusted third-party witnesses as separate
experiments requiring consent and abuse tests.

| Service | Candidate evidence at the provider | Boundary |
| --- | --- | --- |
| Cached attachments | Locally requested, missing third-party ranges received from the authenticated helper and verified against the approved manifest | Count distinct useful ranges once. Exclude originals, self-transfers and duplicate sources. |
| Group history or public content | Needed, previously absent third-party events admitted under current membership and signature checks | Exclude discovery chatter, unsolicited floods and replay. Keep required control traffic independent. |
| [Client mailboxes](network-design-reference.md#client-mailboxes) | Recipient retrieves and admits a new valid envelope through the helper | A grant, a deposit acknowledgement or a delivery receipt alone cannot establish useful storage by a particular helper. Check a new depositor only. Honor existing pickup, acknowledgement, revocation and deletion rights. |
| Call forwarding | Useful authenticated media observed on an attributed forwarding path | Defer until path attribution is reliable. Never interrupt an active call to adjust preference. |

Never gate original sends, basic chat, direct delivery, linked-device sync,
account recovery, membership changes or safety controls on contribution.
Discovery, incoming help and volunteer admission remain independent.
An exception cannot bypass the underlying access policy.

### Evidence, privacy and abuse resistance after the pilot

- A signed capability announcement identifies the claimant. It earns no
  eligibility. A fresh response to a one-use challenge can demonstrate
  availability for that request only. Do not mint credit for probes, uptime,
  settings screenshots, client versions or self-reported byte counters.
- At the receiving node, correlate the requested object and outstanding
  operation with the authenticated serving device and verified completion.
  Attribute concurrent downloads only to the first valid source of each
  missing range. Ignore retries, partial failures and the local account's
  other devices. A new identity starts unknown. Group certified siblings for
  rate limits and queue turns, but do not transfer eligibility to a new device.
- Trial a rolling seven-day window with at least two distinct useful objects
  in separate sessions. Cap counted work per object, author, account and day.
  Test thresholds against tiny files, synthetic content and sparse LAN use.
  These values are experimental. Recent help cannot prove continuous sharing.
  Colluding identities can still manufacture apparent demand. No global score,
  transferable points, peer-supplied testimonials or public contributor list.
- Keep bounded, expiring evidence in the local encrypted profile under the
  core service owner. Use keyed deduplication tokens and coarse time buckets.
  Retain no payload, filename, message text or exportable relationship graph.
  Purge on opt-out, scope removal or profile deletion. Missing or corrupt
  evidence means unknown. Let users inspect and reset local history.
- Evaluate a shared policy after normal authorization and before reserving
  optional capacity. Return ordinary, preferred or denied with a local reason.
  Recheck current permissions before service. Observe completion in the
  relevant receiving path, never in UI code. Avoid synthetic transfers,
  periodic probes and new idle timers.

### Expansion and acceptance

1. With opt-in local measurement, compare ordinary and preferred scheduling
   under the same offered load. Measure contributor and newcomer wait times,
   starvation, useful throughput, CPU, bytes and retained state. Check idle
   behavior after all requests finish.
2. Enable strict admission only after testing cold starts, exceptions,
   unavailable evidence, expiry, restart, opt-out and older clients. Verify
   that fake claims, replay, split ranges and linked devices gain no extra turns.
3. Expand service by service after validating attribution and continuity.
   Test mailbox pickup after eligibility expires, uninterrupted calls, and
   unchanged basic chat when every volunteer chooses strict admission.
