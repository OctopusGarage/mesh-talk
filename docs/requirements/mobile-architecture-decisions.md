# Mobile architecture decisions

Use this record when evaluating a new mobile transport, client or deployment.
[Shared clients and post offices](../architecture/shared-client-office-architecture.md) owns
the current component boundaries. [Link devices](../help/topics/link-devices.md)
owns setup. The browser grant and revocation checks here apply to the paired
PWA. For native devices sharing a desktop account, see the
[native Android design](../architecture/android-client-design.md) and
[Android readiness checks](android-client-readiness.md).

## Which experiment did we evaluate?

The old branch diverged at 0d7ae04bf. Its first 21 changes have matching
source trees in the main history, through 16cd26c97 and c7d89c922 (tree
e628262b1f5a00651a8ad6cd76aed7b118132886). They cover the early Vue client,
the Rust and React rewrite, sync fingerprints, bounded storage, media intent,
profiles, themes and hotspot guidance. No second import is needed.

Three later changes were unique. These identifiers are provenance only.
This guide does not require the old repository ref or its binaries.

| Revision | Experiment or review | What survives |
| --- | --- | --- |
| 26d7c68a5 | Combined mobile prototype, including the architecture review, topology sketches, browser deployment, a Rust WASM node and signaling service | Alternative transport and UI boundaries below |
| 56b0cbd74 | Feasibility review and corrections to the early pure-LAN deployment assumptions | Failure cases and release gates below |
| 1cd7e78e0 | Native Android feasibility and build discussion | Android port checklist and evidence requirements |

The prototype ran a React single-pane client over a browser command adapter.
A stateful WASM node owned an event log and ratchet sessions. A WebSocket
room exchanged SDP and ICE. An ordered WebRTC data channel carried Noise
frames to a desktop hub. That hub participated in LAN synchronization and
exchanged presence and relay announcements with other desktops. Signaling
could succeed while the actual data channel failed. The hub remained on the
data path. A phone could learn a second relay only after reaching a first one.

The 2026-10 review observed browser persistence in isolation. The gateway
test and a minimal WebRTC control both failed in the same virtual network.
That result did not isolate a product defect. The two-desktop bridge assertion
checked that the other desktop appeared in the roster. It did not verify a
message and reply. There was no physical Android sign-off. Early sketches
claiming a certificate-free install from any LAN IP were superseded.

## Decisions and reopening conditions

| Choice | Benefit and cost | Revisit when |
| --- | --- | --- |
| Stable HTTPS shell, separate gateway and office origins | Desktop address churn leaves installation storage intact. The shell origin must remain available for installation and upgrades. Moving the shell origin requires explicit device enrollment or a reviewed migration. | A managed offline fleet needs a separately hosted, stable trusted origin. |
| Independent device certified by an existing account | A user can revoke one phone. New installation still needs approval. A password or a synced passkey alone cannot restore old history. | A recovery design proves account authorization, independent sessions and safe history recovery without cloning live ratchets. |
| Foreground HTTPS/WSS with multiple approved endpoints | Direct PC, LAN office and hosted office can be evaluated independently. Office custody may outlive the sender and still needs a path to the recipient. | A measured media or bulk transfer workload justifies a direct path with explicit consent, bounded buffering, cancellation and relay fallback. |
| Keep browser I/O and lifecycle in TypeScript, share portable rules through existing Rust/WASM modules | Avoid a second full log and repeated snapshots. Requires interoperability fixtures for every decision shared with native clients. | A new shared rule can remove duplicate behavior with measured shell, initialization and memory costs. |
| Account-scoped directory, device-specific sessions | Display names and addresses can change. Session state, queued work and receipt evidence must stay bound to the authenticated device. | A replacement protocol can prove safe session continuity across device changes. |
| Phone-specific UI with explicit capabilities | Simple text and reply remain usable without desktop-only controls. More UI behavior must be checked across clients. | Share a presentation rule when the inputs, ownership and unsupported states agree. |

## Patterns to preserve

- **Discovery.** Native signed advertisements provide candidates. A stable
  local hostname can follow DHCP. If an OS does not publish it, evaluate a
  DNS-SD responder owned by the listener. Register only the real bound port,
  handle name collisions and interface changes, and unregister on shutdown.
  Keep the current signed directory authoritative. Never grant access from
  multicast, DNS, a URL query, shared Wi-Fi or a signaling room.
- **Startup.** A QR needs a running authenticated listener. Reconcile desired
  and actual state on login, listener readiness and restart in either order.
  Do not substitute a default port after a bind failure. A phone joining
  first must recover without room ordering or a new identity.
- **Transport.** A trusted web origin, LAN HTTPS trust, account permission
  and WebRTC peer authentication are separate checks. Host-only ICE cannot
  provide a general cross-network path. A future DataChannel transport must
  bound inbound queues and outgoing buffered bytes, negotiate roles explicitly,
  verify the expected peer and close losing attempts. Keep ordinary messages
  independent of ICE and TURN.
- **Work and persistence.** Use signed versions and cursor changes rather
  than recurring full synchronization. Scope a conditional directory version
  to the responding desktop identity and origin, including failover during
  the challenge. An unchanged reply from one owner says nothing about a new
  owner's withdrawals. Coalesce wakeups and bound stored candidates. Avoid
  plaintext saved credentials, independent log/session snapshot writes and
  silent recovery to an empty session after a failed decrypt.
- **Interaction.** Launch to the list unless explicitly restoring a chat or
  handling a bound notification. Preserve drafts by verified conversation.
  Disambiguate duplicate names including the recent shortcut. Expose actions
  only when supported. The prototype displayed some controls whose commands
  returned empty data or silently ignored writes, including favorites and
  channel sends. Validate actual saved state after reload. Keep a cached
  contact visible offline without claiming live presence.
- **Failure guidance.** Show actionable recovery when an operation actually
  needs it. Distinguish offline, local trust, permission denial and missing
  recipient evidence. A hotspot may provide a LAN, subject to isolation.
  Never advise disabling certificate checks or clearing site data to reconnect.

## Acceptance matrix

Use two desktops A and B, a phone enrolled by A and an independently operated
office. Record the original phone identity. Send unique text to B and reply
from B's ordinary conversation. Verify both bodies, ordering, exactly one
visible copy per endpoint, recipient evidence and the sender's other device
after it returns. Preserve any pending logical message ID on retry.

| Perturbation | Required observation |
| --- | --- |
| Start phone first, then A. Reverse login and listener startup. Restart the relay. | No false ready QR or stuck waiting role. No repeat enrollment. |
| Change A's DHCP lease with the same trusted name. Then change Wi-Fi, with a stale cached endpoint. | Same account and device. A fresh authenticated route works. No requirement to clear storage. |
| Reuse a name with a different key, change the certificate, or revoke the phone. | No silent trust transfer. A denial cannot be bypassed by retrying the same forbidden operation elsewhere. |
| Switch desktops with equal directory contents, then withdraw a sibling. | First read against each new owner returns a snapshot. Only the enrolled primary can retire its sibling set. |
| Isolate Wi-Fi clients, block multicast, cross subnets, stop A or stop every route. | Report unavailable paths accurately. An authorized alternative works when present. Otherwise queue durably and resume once. |
| Lock the screen, suspend, resume and relaunch offline. | Retain the identity and drafts. A push is a hint. Reconcile missing messages on return. |
| Remove access to a credential or damage a checkpoint. | Stop protected work. No replacement identity, empty-session fallback or invented delivery. |
| Rotate, open the keyboard, search older messages, clear search, switch chats and return. | Keep the intended chat, scroll anchor and draft. No cross-chat results or receipt changes from browsing local history. |

Use the [mobile acceptance inventory](../evals/README.md#mobile-pwa-acceptance-inventory)
for automated coverage. Browser fixtures can model changed route ownership,
network loss and storage faults. They do not establish real DHCP migration,
radio transitions, background execution or device-specific trust behavior.
