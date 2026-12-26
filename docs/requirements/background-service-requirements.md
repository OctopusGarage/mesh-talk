# Independent background service and multiple clients

**Status — proposed for future development.** This document expands the
[product roadmap](../roadmap.md#replaceable-clients-and-community-marketplace).
It describes desired outcomes and acceptance scenarios. Release dates,
process layout, interface protocols, SDK languages and distribution formats
remain open. The [shared runtime design](../architecture/shared-runtime-design.md) proposes
an architecture and implementation sequence for these requirements.
See the [documentation hub](../README.md) for shipped capabilities.

## Product goal

A user starts a file transfer, quits the desktop client completely and leaves
the computer running. The transfer continues. A new request arrives in a
conversation shared with the user's AI assistant. The assistant handles the
request and replies. When the user reopens the desktop client, they can see
the transfer result, the request and the reply.

The same workflow should work on a server that has never had a graphical
desktop. Users choose which clients to install and when to run them. Developers
can also package the communication engine inside a product of their own.

Keep local identities, user-controlled data, end-to-end encryption and direct
LAN communication without a required central server. Background operation
depends on the host being able to run, valid authorization and available
network paths. It cannot guarantee recipient delivery.

## Ways to use Mesh Talk

| User goal | Required experience |
| --- | --- |
| Install one desktop app | A single installation handles service startup and connection. Ordinary use requires no manual service administration. |
| Keep working after the GUI exits | Run the service independently, even with zero connected clients. Reopen the GUI on demand. |
| Work in a terminal | Use a command-line client (CLI) for scripts and a terminal interface (TUI) for interactive work, including over SSH. |
| Operate a personal server | Install only the service and selected tools on a server, NAS or dedicated agent host. Complete setup and recovery without a GUI. |
| Run an AI-only installation | Authorize an agent or bot to receive requests and return results without a human client staying connected. |
| Replace the official interface | Connect a custom application to the user's running service, alone or alongside other clients. |
| Distribute an independent app | Bundle the engine with a different interface, brand and workflow. Users need no separate Mesh Talk installation. |

These are combinations users should be able to choose. They need not be
separate editions. A desktop bundle should remain convenient even when its
components can also be installed, upgraded and operated independently.

## Service lifecycle and ownership

Users must be able to inspect, start, stop and restart the service, choose
automatic startup where supported, and decide whether it stays active after
the last client exits. Show what will keep running before the user exits.

| Action | Expected behavior |
| --- | --- |
| Hide a window | Only visibility changes. |
| Quit, crash or update a client | In background mode, release that client's resources. Other clients, active communications and accepted work continue. |
| Reopen or attach a client | Connect to the existing service, authenticate and recover the latest authorized state, including progress and failures. |
| Lock a client | Protect its local view. Show which background activities and independent grants remain active. |
| Lock the account or sign out | Enforce the account’s access policy across all clients. Sign-out ends that account session and invalidates its delegated access. |
| Stop the service | Warn about affected clients and work, stop accepting requests, preserve recoverable state and signal disconnection. |
| Quit completely | Stop the local service and official desktop client. Respect an explicit stop instead of immediately relaunching the service. |

One running owner manages each local device profile, including keys, history,
connections and pending work. Concurrent clients share that state. Starting a
second service or embedded app against the same profile must never create a
second writer. Connecting a client does not enroll another mesh device.
[Linked devices](../architecture/multi-device-sync-design.md) remain a separate user choice.

## Background work and recovery

With no connected interface, the service must be able to maintain discovery
and connections, receive and synchronize messages, retry eligible sends,
track delivery, process group changes, continue approved transfers and
receive new authorized work. Apply the user's file, privacy and network
policies throughout. A request for a camera, microphone, screen capture or
manual approval must wait for an eligible client or report that it cannot
proceed. An incoming call signal alone cannot authorize capture.

- Give accepted work a stable reference. Expose pending, running, waiting,
  completed, failed and cancelled outcomes as applicable. Support inspection,
  cancellation and safe retry where the operation allows them.
- Distinguish service acceptance, delivery to a recipient, read state and
  completion of an external task. A successful send proves no task result.
- Preserve recoverable work across interruptions. After a restart, surface
  incomplete or uncertain outcomes and avoid repeating irreversible actions.
  Retrying an accepted request must not create a duplicate within the documented
  retry window.
- Keep shared business state consistent across clients. Report conflicting
  changes explicitly. Keep layout, selection and other interface preferences
  local unless the user chooses to share them.

## Public interface and client capabilities

Official and independent clients should use the same documented business
operations under equivalent permissions. A developer should be able to build
a complete messaging client without private desktop commands, direct database
access or device secrets.

| Area | Operations to support |
| --- | --- |
| Service and identity | Inspect health, versions and capabilities. Manage setup, accounts, sessions, devices and authorized clients. |
| Conversations | Manage contacts, presence observations, groups and membership. List conversations, page through history and search permitted content. |
| Messaging and files | Send, receive and reply. Track delivery, offer and accept files, inspect progress and cancel eligible transfers. |
| Automation | Submit and inspect work, receive events, acknowledge processing and return results. |
| Administration | Manage policies, grants, backup, recovery, updates and privacy-preserving diagnostics. |

The CLI should support non-interactive use, structured output, stable exit
statuses and actionable errors. An interactive TUI should support conversation
navigation, live chat, history, search and transfers. Clients such as IDE
extensions, scripts and MCP adapters may expose smaller subsets.

Publish request, response, error, pagination, retry and event semantics.
Allow clients to discover supported operations and versions. Document
compatibility and deprecation windows. An incompatible client should explain
how to recover without disrupting other clients or altering stored data.

### Events and disconnected clients

Allow subscriptions by event type and authorized conversation. Cover incoming
messages, delivery, presence, membership, files, tasks, service state and
authorization changes. Deliver updates without continuous client polling.

Each subscriber should be able to resume from its last acknowledged position
within a documented retention window. Provide stable identifiers for duplicate
detection. If a gap can no longer be replayed, report it and offer an authorized
state refresh. Identify any pending work that needs reconciliation. A slow or
offline subscriber must neither block other clients nor cause unbounded storage.
Apply current permissions to live events, replay and refresh alike.

## Agents, permissions and unattended operation

Support a personal assistant acting under a limited delegation, a bot with
its own identity and multiple agents with different responsibilities. Users
choose the agent, model and tools. Mesh Talk carries requests, authorization
context and results. The external agent decides how to interpret a request
and must separately authorize any tool execution.

For example, an assistant may read and reply in one support group while a
build script may only post notifications. Neither needs access to unrelated
history, device keys or account administration.

- Identify each client. Let the user inspect active connections, permitted
  actions, conversation scope, expiration, background access and recent
  activity without exposing message bodies or secrets in diagnostics.
- Grant reading history, subscribing, sending, file access and administration
  separately. Require explicit consent for unattended access and any automatic
  unlock after restart. Display when human unlock or approval is required.
- Allow immediate revocation. Recheck access before accepting queued work
  and before releasing data. Disconnect revoked subscriptions and reject stale
  credentials after account changes. Explain which earlier actions have
  already taken effect.
- Support provisioning, reviewing and revoking grants from a headless host.
  Installing a service alone must not grant applications access to an account.

## Two ways to build another application

The public Mesh Talk App SDK should support two distinct developer needs.

| Integration | Developer experience | Lifecycle owner |
| --- | --- | --- |
| Client SDK | Attach a new interface or automation tool to an existing service and use the user's authorized state. | The service continues when the client exits. |
| Embedded runtime SDK | Ship a standalone application with its own data directory, interface, policies and packaging. Start and stop the engine directly. | The embedding application controls the engine's lifetime. |

Both should provide the same Mesh Talk business behavior for equivalent
operations. Publish examples for both, including setup, events, errors and
recovery. Keep the [Mesh Foundation SDK](../architecture/sdk-business-boundary.md) available
at its separate level for developers who need protocol and storage primitives.
A community marketplace may distribute clients later. Independent development
and installation must remain possible without marketplace participation.

## Suggested priorities

| Priority | Product outcome |
| --- | --- |
| P0 | Independently operable service, headless setup and administration, desktop exit and reconnect, shared state, scoped access and recoverable background work. |
| P1 | Scriptable CLI, documented public operations, resumable events, unattended agents and a client SDK demonstrated by an independent client. |
| P2 | Interactive terminal experience, embedded SDK, independently packaged applications and broader deployment options such as containers and low-resource hosts. |
| P3 | Evaluate remote access to a personal service, web and mobile clients and wider distribution options. |

Plan for both SDK uses from the outset. Evaluate desktop support on macOS,
Windows and Linux, and headless operation on Linux, including ARM64 and
x86-64 targets. Platform commitments depend on validation.

Running a service on a server does not require exposing its management
interface over the network. Keep remote client access off by default.
Before enabling it, define pairing, transport protection, revocation and what
plaintext a remote endpoint can see. Coordinate with the
[paired mobile client proposal](../roadmap.md#mobile-pwa-and-paired-communication-nodes).

## Acceptance scenarios

Use these scenarios to evaluate future releases against their declared scope.

1. **Exit during a transfer.** Terminate the GUI process during an approved
   transfer. Exchange messages with a reachable peer while no client is
   connected. Reopen the GUI and verify the file, messages and final status
   without a second device session. Repeat with a client crash.
2. **Start from a bare server.** Provision an identity and an agent without
   installing a desktop. Receive a request, return a result, restart the host
   and verify the selected unlock policy. Exercise backup, recovery and
   revocation entirely from the terminal.
3. **Share one profile.** Use a GUI, terminal and custom client concurrently.
   Change membership, send a message and interrupt one client. Verify the
   remaining clients agree, the returning client catches up and a second
   writer cannot open the profile.
4. **Recover interrupted work.** Interrupt the network and restart the service
   after acceptance but before the caller receives a response. Retry with
   the same reference and verify a single accepted operation. Check that
   cancellation and unrecoverable failures remain visible.
5. **Resume an agent safely.** Disconnect a subscriber, receive several
   requests and reconnect. Verify replay, duplicate detection and an explicit
   gap after retention expires. Revoke access while work is queued. Verify
   that stale requests and replay cannot bypass the new permissions.
6. **Replace the UI.** From a fresh project, use only the documented client
   SDK to list conversations, exchange messages and files with an official
   client, inspect delivery and reconnect. Repeat with the official local GUI
   uninstalled. Verify a version mismatch produces a useful error.
7. **Ship a standalone app.** Package a different interface with the embedded
   engine. On a clean machine, create an identity, exchange messages with
   an official peer and recover history after restart without installing a
   separate service or importing official UI code.
8. **Measure unattended operation.** Set per-platform budgets before release.
   Measure startup, memory, CPU, energy, disk and network use with zero clients,
   several clients, a stalled subscriber and active transfers. Verify bounded
   queues, resource reclamation after disconnect and return to idle after
   work completes. Follow the [performance requirements](../performance-requirements.md).
