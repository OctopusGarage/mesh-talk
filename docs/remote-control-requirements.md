# Remote control across linked computers and the mobile PWA

**Status** — Future requirements. The [roadmap](roadmap.md#remote-computer-control)
sets the sequence. Phase 1 is PC-to-PC. The mobile PWA becomes a controller
later. No remote desktop capability or relay provider is implied by today's
phone pairing, window sharing or post-office access.

## User outcome and scope

From a laptop, I can select my other computer by name, verify which machine
answered, see its screen and use its keyboard and pointer. This should work
at home and across two private networks without configuring inbound port
forwarding. I can tell who is connected and stop the session at either end.

| Milestone              | Controller                   | Host                                          | Completion evidence                                                                                       |
| ---------------------- | ---------------------------- | --------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| Phase 1, local         | Native desktop               | Another certified desktop on the same account | A chosen display updates live and authorized input changes the intended application.                      |
| Phase 1, cross-network | Native desktop               | Same host behind a different NAT              | Repeat the interaction without an inbound port mapping, including a case where direct connectivity fails. |
| Later, mobile          | Paired PWA in the foreground | An explicitly authorized desktop              | Touch, text entry, interruption and revocation work on real phones.                                       |

Start with attended sessions as the proposed default. This lets someone at
the host approve access and stop it immediately. It does **not** cover an
empty home office. Before committing to unattended use, resolve the separate
[access decision](#unattended-access-decision). A LAN demonstration alone
does not complete Phase 1.

Exclude access to other accounts, controlling a phone, system login screens,
privilege prompts, background services before sign-in, waking a sleeping PC,
remote shell access and automatic file or clipboard sharing from Phase 1.

## Phase 1 experience

1. **Choose a computer.** Open Message Yourself → Devices. Show the device
   name, platform and last observation. Distinguish this PC, offline, unsupported
   version, access disabled and no usable route. Never infer permission or
   live reachability from a green presence indicator.
2. **Request access.** Select View screen or Request control. Show the exact
   target and whether an external relay may be used. A request has a short
   expiry. The controller can cancel while waiting.
3. **Approve locally.** On the unlocked host, show the requesting device,
   fingerprint, requested rights and display selector. Offer Deny, View only
   and Allow control when permitted. A request for viewing cannot silently
   gain input rights. Check native permissions before starting capture.
4. **Interact.** Show the host name, active rights, connection type, image
   quality and Disconnect. Support fit, actual size, scrolling, pointer
   movement, clicks, drag, wheel, typing and common shortcuts. Keep a local
   escape gesture. Never send local unlock credentials or reserved system keys.
5. **Stay in control.** Keep an unmistakable host indicator with the controller
   name, Pause input, Stop and Revoke. Local input and Stop remain usable.
   Permit one controller per host initially. Reject competing requests
   without replacing the active session.
6. **Finish.** Both sides show who ended the session or why it failed.
   Release held keys and buttons, stop capture, close streams, clear pending
   input and release relay allocations. Reconnecting requires a new grant.

For multiple displays, start with one host-selected display. Preserve pointer
alignment across scaling, letterboxing, mixed DPI and resolution changes.
Suspend input while geometry is stale. If the display disappears, stop
sharing until the host chooses again. Never expand the capture area silently.

## Session authority and failure handling

The host owns access. Use [linked-device identity](help/topics/link-devices.md)
to identify both endpoints. Require a current same-account certificate, the
exact host and controller keys, local host policy and a live session grant.
Pairing, a chat grant, a tailnet route and a mailbox grant each have narrower
purposes. None authorizes screen capture or input.

- Keep remote access off by default. Store host policy locally per user and
  device outside synchronized preferences. Keep session grants in memory.
  Newly linked or restored devices need their own approval.
- Bind approval to the authenticated endpoints, fresh session ID, scope,
  selected display and expiry. Authenticate the negotiated media endpoints.
  Reject altered, duplicate, expired, out-of-order or previous-session input.
  Never queue controls in chat, account sync, the PWA outbox or office custody.
- Recheck authority before capture and input. Revocation cancels pending
  work and ends active access. Do not hold a grant lock while waiting for
  human approval, media setup or network I/O. Late success cannot reopen a
  canceled session.
- On app or OS lock, sign-out, account switch, permission loss, sleep,
  session expiry or lost connectivity, stop input immediately on detection
  and end capture. Use a bounded liveness deadline for silent partitions.
  On resume, show the reason and offer a fresh request. Never replay input.
- Distinguish denied, timed out, canceled, unsupported, blocked by the OS,
  no route, relay unavailable and media stalled. Report connected only
  after the controller decodes a fresh frame. Show control enabled only
  after the host confirms input permission.
- Retain bounded local activity metadata for device, time, scope, route
  class and outcome. Exclude frames, keystrokes, clipboard contents, tokens
  and connection secrets from logs, diagnostics and support exports.

### Unattended access decision

For a user away from home, decide whether Phase 1 must also support a
pre-authorized, already signed-in computer. Require a separate opt-in on
that host, local identity verification, an exact controller allowlist,
expiring scope, visible activity and an independently usable revocation
path for a lost controller. Define the behavior during a network partition
and prove revocation on reconnect. Never infer unattended permission from
same-account login. Keep this mode disabled until those decisions and
failure tests are complete.

## Connectivity across private networks

Separate **signaling** (finding a live peer and negotiating a session) from
**media and input** (carrying pixels and interaction). Reuse the
[communication contracts](communication-channels.md) and evaluate the
existing call media stack. Current [window sharing](help/topics/calls.md#share-a-window)
does not establish full-display capture or native input permission.

Prefer an authenticated direct path when policy permits. Respect relay-only
privacy settings before advertising addresses. If direct setup fails, use
only an approved fallback. Show the selected path and explain any required
external service. Preserve local operation during public infrastructure outages.

### Option A — Extend the public Cloudflare post office

Evaluate the [public post office](post-office-federation.md#browser-access-and-public-post-office)
as the entry point so both PCs can initiate outbound connections. Add an
explicit live-session capability for short-lived invitations, replies and
route negotiation. Require a currently reachable host. Never deliver a
stale invitation after it comes online.

For WebRTC, evaluate [Cloudflare Realtime TURN](https://developers.cloudflare.com/realtime/turn/)
for relaying media and input when direct negotiation fails. Compare this
with a dedicated live forwarding service operated alongside the office.
The existing mailbox API supplies no evidence of interactive throughput.
Keep relay credentials short-lived and scoped. The office may coordinate
access to relay capacity but cannot approve control or decrypt the session.

Measure public egress per session-hour, operator cost, concurrent sessions,
regional latency and abuse limits. Isolate relay quotas and queues from
ordinary mailbox delivery. Exhaustion must produce a clear error and leave
chat usable. Offer a self-hosted path where deployment policy requires it.

### Option B — Optional embedded Tailscale

Follow the [built-in Tailscale evaluation](roadmap.md#built-in-tailscale-for-cross-network-connectivity).
First establish a baseline with an existing approved tailnet. Then evaluate
an opt-in app-managed node on each PC. Compare direct connections and
[relay fallback](https://tailscale.com/docs/reference/connection-types)
under restrictive NAT and blocked UDP. Verify that the negotiated media
actually traverses the intended path.

Document who manages enrollment, coordination, network policy, node expiry,
revocation and removal. Scope connectivity to the intended application.
Compare clean-install steps, package growth, updates, startup, idle resource
use and behavior after sign-out. Preserve Mesh Talk identity and consent
even when both endpoints are reachable on the tailnet.

### Selection criteria

Prototype both paths against the same PC pair, workload and network
conditions. Prioritize the public-office experiment for reuse by a future
browser controller. Keep the provider choice open. Phase 1 needs one proven
external route, not two production integrations.

| Question                          | Evidence to record for each route                                                                                                    |
| --------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Can a new user connect?           | Setup steps, accounts required, time to first decoded frame, success rate and reason for each failure.                               |
| Can the user work comfortably?    | Median and p95 input-to-visible-response latency, frame rate, stalls and text readability during typing, scrolling and window moves. |
| Does fallback actually work?      | Selected signaling and media paths on LAN, separate NATs, restrictive NAT, blocked UDP and relay outage.                             |
| What does it cost?                | CPU, memory, bandwidth, relay bytes and cost per hour, package size and return to idle after disconnect.                             |
| Who can observe or revoke access? | Address exposure, relay-visible metadata, credential lifetime and time until revoked input is rejected.                              |

Record hardware, OS versions, display resolution, network impairment and
sample counts. Agree numerical release thresholds from prototype results
before rollout. Do not claim support based on signaling success alone.

## Later PWA controller

Add Devices beside the existing phone pairing experience. Start with the
paired computer. Show other linked PCs only when each can independently
authenticate and approve the phone. A forwarding computer cannot delegate
its own control rights. Keep messaging available on older gateways.

- Reuse the phone key, gateway identity challenge and HTTPS origin checks.
  Add separate capability negotiation and session authorization. Keep
  account-chat, office mailbox and remote access grants independent.
- Treat the origin that publishes PWA scripts as part of the trust boundary.
  Review deployment access, cached revisions, browser storage loss and
  re-enrollment before enabling control. Revoking a phone must invalidate
  its active remote sessions. Explain remaining grants at other hosts.
- Provide view-only first, then pinch zoom, pan, touch pointer, drag,
  secondary click and software keyboard. Distinguish gestures that move
  the viewport from gestures sent to the PC.
- On backgrounding, page reload or screen lock, suspend input and close the
  session. The host deadline must also work when the browser disappears
  without sending a close event. Test installed iOS and Android clients,
  network changes and interrupted sessions. Do not assume a browser can
  join an embedded desktop tailnet.

## Separate follow-up capabilities

| Capability    | User outcome and permission boundary                                                                                                                                        |
| ------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Device status | Request a fresh, minimal status snapshot or ring a selected PC. Keep device management separate from viewing its screen.                                                    |
| Remote files  | Browse host-selected directories read-only first. Authorize uploads and mutations separately. Verify completed bytes and support cancellation.                              |
| Clipboard     | Explicitly send or retrieve selected content. No continuous capture or automatic synchronization.                                                                           |
| Agent tasks   | Start an approved task in a selected workspace, follow progress, cancel and retrieve results. Define expiry, deduplication and approval independently of interactive input. |

## Phase 1 acceptance checklist

Run each supported controller/host direction on real desktops. Publish the
tested macOS, Windows and Linux combinations and any view-only restrictions.
Use test accounts and isolated machines for native input tests.

| ID    | Scenario                                                                  | Required result                                                                                                                       |
| ----- | ------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------- |
| RC-01 | Two linked PCs on LAN with public services unavailable                    | Select the correct PC, see live changes, type a test phrase, drag a window and disconnect locally.                                    |
| RC-02 | Separate private networks, no inbound port configuration                  | Complete RC-01. Force direct failure and repeat through the approved relay with observed media-path evidence.                         |
| RC-03 | Wrong account, replaced device key, revoked controller or chat-only grant | Reject before capture or input. No other linked device receives the request.                                                          |
| RC-04 | View-only approval, denied escalation, concurrent controller              | Viewing remains scoped. No unauthorized click or key changes the host.                                                                |
| RC-05 | Cancel during approval, expire while offline, replay after reconnect      | No late prompt, capture, input or resurrected session.                                                                                |
| RC-06 | Stop or revoke during a drag, lock, sleep, crash or lose the route        | Release input, stop frames, reclaim resources and require fresh approval.                                                             |
| RC-07 | Mixed DPI, display removal, denied native permissions                     | Correct targeting or a safe pause with actionable recovery. No fallback capture of another display.                                   |
| RC-08 | Relay quota exhausted during simultaneous chat and transfer               | Report failure, preserve messaging and avoid unbounded buffering or retries.                                                          |
| RC-09 | Repeated sessions and idle recovery                                       | No capture or input hooks at startup or idle. Bound active queues, discard stale frames and verify return to baseline after teardown. |

Apply the [performance checklist](performance-requirements.md#apply-to-every-feature)
and [network acceptance boundaries](network-design-reference.md). Record
unverified combinations explicitly. Browser acceptance belongs to the later
mobile milestone.
