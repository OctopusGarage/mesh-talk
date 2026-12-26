# Shared runtime and independent clients

**Proposed architecture and delivery sequence.** The first change extracts a Rust
application layer inside the existing desktop process. A later release can move
that same layer into a local service when clients need independent lifetimes.
The [requirements](../requirements/background-service-requirements.md) own user outcomes and
acceptance scenarios. This design maps those outcomes to implementation boundaries
and release gates. Package names are illustrative. GPUI selection, transport
encoding, platform support and distribution channels still need validation.

## The experience to build

A user installs a desktop bundle and starts a transfer. They install a second
interface, authorize it and see the same transfer. Both interfaces can close
while the transfer continues. On return, either client can inspect the result.
Uninstalling the first interface leaves the second usable. The user can also
stop the service explicitly. No vendor server or manual daemon setup is required
for ordinary desktop use.

**One running owner per local device profile.** Attaching another interface
does not enroll a device. The owner alone manages keys, writable stores, the
participant node, pending work and delivery state. Keep [local users, accounts
and devices](../../GLOSSARY.md) distinct. Preserve existing profile locations, wire
formats and storage compatibility throughout the UI extraction.

## Components and dependencies

```text
Today     React -> Tauri commands and desktop state -> Core

First     React -> Tauri adapter -> Rust application -> Core
                                  ^
          headless test caller ---+

Target    Tauri UI     native UI     CLI/TUI     independent clients
              |            |            |                |
              +------------+------------+----------------+
                           Client SDK / documented local API
                                      |
                         per-profile runtime host
                                      |
                         shared Rust application
                                      |
                         Core and application protocol
```

| Boundary | Responsibilities |
| --- | --- |
| UI and platform adapters | Render, handle input and accessibility, own window geometry, navigation, selection and scroll. Provide OS prompts, device capture and presentation where required. |
| Client SDK | Find and authenticate the service, negotiate capabilities, make typed requests, manage subscriptions and reconcile after reconnect. A client-only build needs no Core or database dependency. |
| Runtime host | Own process startup, profile exclusion, client identity, local endpoints, lifecycle, task supervision and shutdown. Support administration without a display. |
| Rust application (`mesh-talk-app`) | Own login, session generations, lock policy, authorization, messaging, conversation projections, settings, work status and typed events. Accept platform services explicitly. Keep Tauri, GPUI and WebView types out of its public API and dependency tree. |
| Core and protocol | Retain existing discovery, transport, replication, storage, identity and protocol responsibilities under the [SDK boundary](sdk-business-boundary.md). |

Use direct Rust calls during extraction. Define request, response and error
semantics before selecting a wire encoding. Keep locks, node handles, database
paths and credentials private. Start with modules and split packages only when
independent consumers need them. Official interfaces must exercise the same
documented business operations available to independently developed clients
with equivalent permissions.

## Distribution and installation ownership

| Edition | Contents | Runtime behavior |
| --- | --- | --- |
| Client only | UI and client SDK | Attach to a compatible service or offer to start an installed one. If absent, explain how to obtain it. |
| Bundled | Same client plus a verified official runtime distribution | Provision the shared service if needed. Reuse a compatible installation regardless of which UI arrived first. |
| Runtime only | Service and trusted administration tools | Support desktop, terminal and headless use without installing an official GUI. |
| Standalone embedded | An application linking the engine through an embedded SDK | The embedding product controls lifetime and uses its own profile. It cannot open an active shared profile. |

An independent repository can build both client editions from one UI source
tree. Only packaging adds the runtime payload. Give each UI its own product ID,
preferences, updater and uninstall record. Give the shared runtime a stable
installation identity independent of any UI path. A bundled client still uses
the client protocol. Linking an embedded engine is a separate developer choice.

A trusted runtime installer owns version selection, service registration, repair,
updates and removal. Verify provenance, signature, target OS, architecture and
version before activation. Never delegate replacement of the shared executable
to an arbitrary client. A third-party installer may carry an intact approved
artifact. A modified engine needs separate identity and storage. Publish a
redistribution manifest, license notices and branding rules after dependency
and native asset review.

Removing one client must leave other clients, user data and independently
installed services intact. Offer explicit service removal separately, showing
active work and remaining clients. Preserve profile data unless the user
separately requests deletion. Test deletion of the UI that originally supplied
the runtime, including a cold start after reboot.

## Startup, operation and recovery

1. Resolve the local OS user and profile. Use a private endpoint scoped to that
   identity. Evaluate Unix domain sockets on macOS/Linux and named pipes on
   Windows using [existing IPC experience](../features/bot-integrations.md#desktop-local-agent-access).
   Keep remote management disabled. Agent credentials confer no desktop rights.
2. Connect first. Distinguish absent, starting, explicitly stopped, busy,
   unauthorized, incompatible and unhealthy states. Respect an explicit stop
   until the user requests a start. A timeout alone never authorizes takeover.
3. Serialize cold starts, recheck the endpoint and launch only a verified
   installation. The service itself must acquire the [profile storage lease](../../crates/mesh-talk-core/src/storage/profile.rs)
   before opening writable state. Hold it through worker shutdown. Concurrent
   starters wait within a deadline and either attach or report recovery steps.
4. Verify the peer, negotiate the supported API range and feature set, then
   obtain scoped user authorization. Keep product release, client API, mesh
   protocol and storage compatibility separate. Reject incompatible clients
   without disrupting the running owner or changing data.
5. Return an authorized snapshot with a consistent event position. Replay
   later events using stable IDs and bounded retention. Signal an explicit gap
   when replay expires. Refresh state and reconcile outstanding work. Limit
   queues per subscriber and globally. Disconnect stalled readers without
   blocking producers. Stream attachments separately from bounded control frames.
6. Scope retry keys to account, client and operation. Retain accepted results
   for a documented retry window and reject key reuse with a changed payload.
   After a lost response, query the stable work reference before retrying.
   Distinguish acceptance, delivery, read state and external completion. Expose
   uncertain outcomes after interruption instead of repeating side effects.
7. On service stop, close admission, notify clients, checkpoint recoverable work,
   await worker termination and release profile ownership last. On upgrade,
   stage and verify a replacement first. Resume the previous binary only when
   it can read the resulting data safely. Otherwise stop and offer recovery.

### Privacy and client lifetimes

A hidden window, a detached client, a locked view, a locked account, sign-out
and service shutdown are distinct operations. Let users choose whether the last
client leaving keeps the service active. Show continuing work and independent
grants. Require separate consent for unattended operation and automatic unlock.
Sign-out invalidates delegated access across clients. Background availability
depends on host power, network and authorization.

Use a trusted UI or headless administration tool for consent and revocation.
Bind grants to a client, account, conversation scope, permitted operations and
expiry. Check authority at actual mutation acceptance and before disclosure,
including replay. Revoke subscriptions promptly. An authorized reader can copy
plaintext already delivered. Same-user IPC permissions alone cannot contain
malicious native code with equivalent filesystem access. Start with trusted
clients and require a platform threat review before claiming stronger isolation.

Track focus and active conversation per client and expire disconnected contexts.
Choose one notification presenter per event. Require explicit read evidence.
Report conflicting shared edits. Keep device capture with an eligible authorized
media host. With no such host, surface waiting or unavailable status. A call signal
alone cannot start capture. Test browser-based calls separately from text chat.

## Implementation sequence and release gates

Each stage leaves a usable product. Keep the previous adapter until its replacement
passes the corresponding checks. Move test selectors with the implementation and
retain consumer coverage through [changed-boundary validation](../testing-feedback-loop.md).

### 1. Extract application code in process

- Baseline the current release with fixed profiles and workflows. Inventory
  [host commands](../../src-tauri/src/lib.rs), React callers, errors, event shapes
  and permission checks. Freeze observable IPC behavior in tests.
- Introduce the workspace application library with the roster projection from
  [models](../../src-tauri/src/chat_commands/models.rs) and
  [presence](../../src-tauri/src/chat_commands/presence.rs). Preserve route versus
  presence semantics, snapshot failure recovery and exact runtime revalidation.
- Extract user and session types, then lock policy, startup permits and
  [runtime admission](../../src-tauri/src/runtime_admission.rs). Retain the existing
  guard order, detached work ownership and commit checks. Exercise logout,
  same-owner replacement, lock/unlock during work and exit during startup.
- Move login and [node bootstrap](../../src-tauri/src/runtime_bootstrap.rs), peer
  queries, device and account history, sends and inbound events in separate
  reviews. Leave argument casing, tagged errors and event adaptation in Tauri.
  Preserve history bounds, redaction and reply semantics.

**Gate.** Two temporary profiles exchange a real loopback message through
application APIs without Tauri. Reload history, revoke access and join shutdown.
The shipped desktop still uses its original entry point, installer and data.
No daemon, new listener, persistent cache or new IPC protocol in this stage.

### 2. Detach the UI lifecycle

Move required transfer, retry and synchronization triggers out of mounted views
using the [event](event-driven-design.md) and [scheduled work](scheduled-work.md)
owners. Release subscriptions on detach. Rebuild a client from snapshots and
events. Provide a headless test host for setup, lock, recovery and shutdown.

**Gate.** Drop all UI observers during a transfer, receive messages and reattach.
Check completion, no duplicate notifications, bounded idle work and full resource
reclamation. Process termination is tested after the service split.

### 3. Evaluate a second interface

Use a GPUI text-chat prototype to test the [desktop UI decision](../roadmap.md#desktop-ui-technology-and-native-experience).
Compare equivalent release workflows, IME, accessibility, long lists and media
gaps. Use isolated profiles or mutually exclusive access while hosts embed the
application. Continue the service work even if the prototype is rejected.

**Gate.** Document measured trade-offs, missing operations and coexistence risks.
No UI needs private node access. A second UI remains optional.

### 4. Introduce a local service and CLI

Prove old desktop versions cannot compete for the same writable profile before
enabling concurrent installs. Roll out compatible exclusion first. Block unsafe
legacy coexistence. Compare framed JSON and typed binary control messages using
actual history, file and event workloads. Implement start, stop, status, account
setup, grants, roster, history, send and resumable subscriptions first.

**Gate.** Race two starters, crash the owner, interrupt a reply after acceptance
and recover without a second writer or duplicate send. Complete headless setup,
backup, restore and revocation from a terminal. Verify explicit stop persists
across reconnect attempts.

### 5. Move official clients onto the service

Switch one workflow at a time to the local client SDK. Complete groups, files,
settings, linked devices, privacy, notifications and automation. Keep existing
agent scopes and no broader default permissions. Exercise account replacement,
stalled subscribers, grant expiry, event gaps and concurrent edits.

**Gate.** Kill the GUI during an approved transfer. With zero clients, exchange
messages and finish the transfer. Reattach a GUI and a terminal to one device.
Verify recovery after service restart and denial of stale requests.

### 6. Qualify distribution per platform

Build Runtime Only, Client Only and Bundled artifacts. Test clean machines,
both installation orders, concurrent launch, incompatible versions, interrupted
upgrade, downgrade refusal, reboot and uninstall in both orders. Recheck native
signing, manual installers, updater manifests and the [package size budgets](../updates.md#manual-package-size-budgets).
Measure download and installed sizes separately. Never retain a duplicate Core
in a client-only executable.

**Gate.** Release only combinations passing the platform checks below. Retain
the current release path for unqualified targets. Check storage compatibility
before any rollback.

### 7. Publish the independent developer contract

Document discovery, consent, pagination, errors, cancellation, retries, event
positions, capability negotiation and deprecation windows. Build a clean external
repository using only published artifacts. Test Rust and a non-Rust consumer.
Demonstrate both package variants without official UI code or marketplace
membership. Qualify the embedded SDK separately with independent storage.

**Gate.** Run the [acceptance scenarios](../requirements/background-service-requirements.md#acceptance-scenarios)
for the advertised scope. Record remaining platform and media limitations.
Promote proven behavior into the owning architecture and release guides.

## Platform qualification

| Target | First evidence required |
| --- | --- |
| macOS direct distribution | Test an independently owned signed service, registration, removal, notarization and restart after either UI disappears. [SMAppService](https://developer.apple.com/documentation/servicemanagement/smappservice) requires macOS 13 or later. Resolve older supported targets separately. [App Groups](https://developer.apple.com/documentation/xcode/configuring-app-groups) cannot be assumed across unrelated teams. Review [Mac App Store rules](https://developer.apple.com/app-store/review/guidelines/#hardware-compatibility) separately before promising shared installation. |
| Windows | Verify per-user installation, [named pipe access](https://learn.microsoft.com/en-us/windows/win32/ipc/named-pipe-security-and-access-rights), concurrent logins, signature checks and replacement of in-use binaries. |
| Linux desktop | Use a private [XDG runtime directory](https://specifications.freedesktop.org/basedir/latest/) for sockets. Test DEB/RPM ownership and a stable service path outside [temporary AppImage mounts](https://docs.appimage.org/introduction/software-overview.html). Validate [Flatpak sandbox access](https://docs.flatpak.org/en/latest/sandbox-permissions.html) separately. |
| Linux headless | Exercise ARM64 and x86-64 setup without a graphical session. Test reboot, login expiry, explicit unattended policy and recovery without a GUI. |

Apply the [performance requirements](../performance-requirements.md) before each
rollout. Compare equivalent builds and data for usable startup, reconnect,
process-tree memory, idle CPU and energy, disk and network work, send latency,
scrolling and active transfers. Test zero, multiple and stalled clients. Verify
queue limits, disconnect cleanup and return to idle. Remote administration,
mobile background execution and community marketplace distribution require
separate decisions.
