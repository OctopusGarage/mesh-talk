# Product roadmap

This roadmap tracks product work still to be developed or evaluated. Current
features and their operating contracts are documented in the
[documentation hub](README.md).

## Desktop UI technology and native experience

**Status:** Deferred. Resume with a baseline for the current desktop app.

Evaluate the reported WebView memory use and loading feel on macOS, Windows
and Linux. Web is an optional comparison. Keep three options open: tune the
existing Tauri UI, add another client backed by the shared core, or migrate.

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

## Replaceable clients and community marketplace

**Status:** Future product design. The official app and independently built
apps should use a common Mesh Talk backend service. Developers should be able
to build a complete Mesh Talk app with their own interface and workflows using
a public Mesh Talk App SDK. The SDK should expose Mesh Talk operations while
the backend owns their shared behavior. The underlying Mesh Foundation SDK
supplies [protocol and storage primitives](sdk-business-boundary.md).

- **Client and integration boundaries:** Define how custom frontends, CLI and
  TUI clients, skills and MCP integrations access the common backend. Specify
  the supported operations, permissions and version compatibility. The backend
  deployment model and SDK language bindings remain open.
- **Acceptance:** Choose a concrete second client. From a fresh project, use
  the documented App SDK to build a custom interface that exchanges messages
  with the official app without importing its UI or reimplementing backend
  behavior. Define the workflows needed to demonstrate coverage for a full app.
- **Frontend marketplace:** Define how authors contribute custom clients and
  how those clients are reviewed and distributed.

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

## Mobile PWA and paired communication nodes

**Status:** Available for development testing on Cloudflare. The first milestone
covers phone enrollment through a same-account node, two-way text DMs, offline
queueing and optional post-office custody. See the [pairing steps](help/topics/link-devices.md#pair-a-phone-with-the-browser-gateway-preview)
and [public office setup](post-office-federation.md). The development PWA and
its public office have separate origins and identities. Verify the installed
macOS Safari app in its default configuration before promoting the Pages build.

Host the installable shell on GitHub Pages at `/mesh-talk/pwa/`. Cache it for
offline launch and keep the app origin stable across gateway changes. Review
who can publish under that origin before storing device keys there: browser
storage isolation applies to the entire origin.

### Device identity and HTTPS access

An authorized account device approves the phone as a linked device with its
own keys. The phone encrypts and decrypts messages locally. Pairing with a
gateway is a separate grant: a one-time QR invitation identifies the expected
node and endpoint. Verify the node on reconnect, protect local keys, and
support re-linking and revoking the lost device after browser storage loss.

Use one HTTPS interface for capability discovery, authenticated submission,
incremental retrieval and receipts. Support cross-origin requests from the
PWA origin. Users can keep multiple bindings, select a preferred node and
choose whether failover may send traffic through the public service.

| Entry point | Reachability and responsibilities |
| --- | --- |
| Same-account desktop | Connect by LAN DNS without UDP discovery. Forward to reachable mesh peers while the desktop is online. |
| Reachable post office | Enable browser access explicitly. Accept opaque mail under the existing custody policy while the user's desktop is offline. |
| Cloudflare public post office | Provide a stable public HTTPS endpoint, an independent node identity and a durable mailbox. Accept custody while the user's devices and native peers are offline, then exchange mail when a permitted route returns. |

### Public service and custody

Deploy the Cloudflare service independently. Reuse the existing [post-office
contracts](post-office-federation.md) for envelopes, deduplication, retention,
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

**Status:** Deferred for evaluation. Revisit when deployment evidence shows
that installing or managing a separate VPN client blocks cross-network use.

Evaluate an optional, app-managed Tailscale node for users on different
networks who can join an approved tailnet. The intended outcome is that two
Mesh Talk installations can discover each other, authenticate and exchange a
message with a recipient receipt without a separately installed VPN client.

- **Baseline.** [Routed discovery](routed-network-discovery.md) already uses
  reachable endpoints from an existing Tailscale or EasyTier client. A
  reachable post office can provide encrypted delivery and offline custody.
  Compare the built-in option against those paths and identify where users
  lose time or fail during first delivery.
- **Network ownership.** Decide who enrolls and revokes embedded nodes, which
  tailnet and access policies apply, and who operates coordination and relay
  infrastructure. Keep enrollment opt-in and retain Mesh Talk's own peer
  authentication. Evaluate direct UDP connectivity and relay fallback under
  restrictive NAT or blocked UDP. Tailscale relays live traffic. Post offices
  provide offline custody. See [Tailscale connection types](https://tailscale.com/docs/reference/connection-types).
- **Evidence for a decision.** Compare time and setup steps to first confirmed
  delivery on clean devices across separate networks. If an opt-in prototype
  is warranted, test network changes, sleep and resume, revocation, and relay
  fallback. Measure installer size, startup and idle resource use. Evaluate
  WebRTC call media and large-file throughput separately if either motivates
  the requirement.

## Remote computer control

**Status:** Future exploration. Explore whether Mesh Talk should let users
remotely view and control a computer they own or have permission to access.
Consider Tailscale-style private networking, Cloudflare Tunnel, and self-hosted
relays as connectivity options to evaluate.

Brainstorm the use cases and first deliverable when the project is ready to
revisit this direction. Use the project's existing connectivity, device trust,
and supported platforms at that time to decide whether to start with access to
one's own devices or also support attended remote assistance. Define host
consent, session permissions, visible session state, and how the host can end
or revoke access before selecting a connectivity approach.

## Decentralized shared storage for groups

**Status:** Future exploration. Explore a shared drive where authorized Mesh
Talk group members can add, browse and retrieve files over time, including
when the original uploader is offline. Evaluate eligible Post Office nodes
and dedicated storage nodes as possible hosts for retained file copies.

Revisit the use cases and first deliverable through brainstorming based on the
project's group permissions, file transfer and Post Office capabilities at
that time. Define who can read, upload or remove files, what happens when group
membership changes, and how storage capacity, retention, deletion and recovery
work when a storage node is unavailable. Decide whether and how long-term
group storage can share resources with existing offline message custody.

## Private Markdown notes across linked devices

**Status:** Future exploration. Explore letting users create, edit and read
private Markdown notes in Mesh Talk and access them from linked devices on
the same account. Notes are private by default. Let authors explicitly share
individual notes with selected people for read-only viewing.

Revisit the use cases and first deliverable through brainstorming based on
the project's linked-device trust, account synchronization and storage
capabilities at that time. Define how notes sync after offline edits, how
concurrent edits and deletions are handled, and what happens when a device
is unlinked. For shared notes, decide how recipients are selected, whether
they see a snapshot or later edits, and how access revocation affects copies
already available offline. Decide which Markdown editing, rendering and
import or export features belong in the first version.

## Contribution incentives and resource priority

**Status:** Deferred. Revisit when there is measured contention for optional
shared resources.

Explore whether useful contributions should earn limited scheduling preference
for optional forum content, files or cache forwarding. Basic chat retains its
normal service regardless of contribution. Existing authorization and content
integrity checks still apply.

- **Design goal:** Give peers who make resources available to others earlier
  access to optional shared content when demand is high. A peer may enable
  sharing and receive no requests. When designing the preference, consider
  how to recognize that availability alongside completed transfers, and whether
  contributors experience shorter waits for content.
- **Open decisions:** Define eligible work, how to verify it, who evaluates
  contributions, and whether any reputation can travel between nodes. Points,
  signed receipts and broader reputation aggregation are research options.
- **First experiment:** Under measured contention for one optional resource,
  compare ordinary scheduling with a limited preference based on useful work
  observed by the serving node. Distinguish enabling sharing from completing
  useful forwarding.
- **Acceptance:** Verify that new and low-contribution peers continue to get
  service, basic chat is unaffected, and duplicate or replayed claims do not
  earn extra credit. Measure the CPU, network and storage cost of accounting.
