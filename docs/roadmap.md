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

**Status:** Future product design. Identify a concrete second client and
define the supported interface, permissions and compatibility expectations.
Define the marketplace's contribution model, distribution and review rules
before implementation.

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

**Status:** Deferred. Resume with a feasibility check on physical phones.

Let mobile PWA users send and receive Mesh Talk messages on a local network or
over the public internet. Users explicitly pair with a reachable, authorized
node. A QR code can simplify pairing. Both access paths should work without UDP
discovery. The public path should also work when the phone is already using a
VPN, without requiring a second VPN or private overlay on the phone.

- **Local access:** Let users bind an eligible desktop or post-office node
  using a LAN DNS name. Verify that target mobile browsers can resolve the
  name, reach the node and establish a secure connection while on that LAN.
- **Public access:** Let the PWA bind to and connect directly to an authorized
  internet-facing gateway at a stable HTTPS endpoint to send and receive
  messages. Evaluate a dedicated gateway or a browser-facing extension to an
  existing post-office deployment. Consider Cloudflare or another public
  hosting or ingress option. Define how the gateway reaches the Mesh Talk
  network and which transport, routing and custody responsibilities it owns.
  Local and public bindings may coexist. Preserve the ability to select among
  available authorized nodes.
- **Identity and authorization:** Decide whether the browser joins an existing
  account as a linked device. Define how the browser verifies the paired node
  and protects its keys, and how pairing recovers after browser data loss.
  Scope public gateway access to individual accounts with distinct, revocable
  access credentials. An administrator should be able to remove one account,
  such as a departing organization member, without rotating other accounts'
  credentials. Keep gateway admission separate from Mesh Talk account identity
  and message permissions.
- **Hosting and address changes:** Evaluate stable PWA hosting and how a saved
  binding reconnects when the node's address changes. Verify secure browser
  transport on the target phones.
- **Delivery and performance:** Define what works offline, while the browser is
  suspended and after it resumes. Distinguish local queueing, gateway custody
  and recipient delivery. Measure startup, memory and network use on phones.
- **Existing prototype:** `origin/feature/mobile-pwa` at `1cd7e78e` contains a
  browser node and WebRTC gateway. Its feasibility notes record IP-dependent
  bootstrap, gateway identity verification and plaintext session-password
  persistence as issues to resolve before release.
- **First acceptance scenario:** Pair once, exchange messages in both directions
  with a second desktop, change the gateway IP, and repeat without rescanning
  or losing the browser identity. On a physical phone outside the LAN, verify
  that the PWA sends and receives messages by connecting directly to the
  public gateway without UDP discovery or an additional VPN. Verify failover
  and that revoking one account blocks its gateway access while a second
  authorized account can still send and receive.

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
