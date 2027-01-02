# Mesh Talk documentation

Start with the [user manual](help/README.md) for everyday tasks, the
[installation guide](updates.md) for downloads and updates, or the
[troubleshooting guide](operations/troubleshooting-guide.md) for a problem.

For development, find the [component and source files](#technical-component-index),
check the [decision log](decisions.md) for context and the [roadmap](roadmap.md)
for deferred work.

The decision log records provenance. Current contracts live in the owning
architecture, network, performance, feature, and module guides listed below.

## Features and integrations

- **Accounts and devices** — [Profiles and verification](features/peer-trust.md),
  [linking devices](help/topics/link-devices.md), [backup and recovery](features/backup-recovery.md).
- **Preferences and privacy** — [Settings](features/settings.md),
  [privacy controls](features/privacy-controls.md), [customization packs](features/customization-packs.md).
- **Conversations** — [Delivery status](help/topics/delivery.md),
  [group reception and history](features/group-conversation-reception.md),
  [forwarding](features/message-forwarding.md), [favorites](features/favorites.md).
- **Files and sharing** — [Send files](help/topics/send-files.md),
  [Mesh Drive](features/mesh-drive.md), [temporary LAN review](features/lan-review.md).
- **Automation** — [Bot and local agent access](features/bot-integrations.md),
  [public documentation MCP](../tools/help/README.md).

## Networks and deployment

- Choose a [network topology](network/network-topologies.md) and configure
  [routed discovery](network/routed-network-discovery.md). For experimental
  device links, see [native Bluetooth](network/native-bluetooth.md).
- [Deploy a node](operations/deployment-guide.md), check
  [platform permissions](operations/platform-permissions.md) and choose a
  [post-office release](post-office-release.md). Service instructions cover
  [macOS](operations/post-office-macos-service.md) and [Windows](operations/post-office-windows-service.md).
- Before connecting relays, review [federation](network/post-office-federation.md)
  and [mailbox metadata privacy](network/post-office-metadata-privacy.md).

## Architecture

- **System model** — [Architecture](ARCHITECTURE.md), [domain glossary](glossary.md),
  [domain conventions](architecture/domain-design.md), [network contracts](network-design-reference.md).
- **Long-term decisions** — [Architecture decision records](adr/README.md),
  with the [project decision log](decisions.md) for chronological provenance.
- **Ownership** — [Module boundaries](architecture/module-boundaries.md),
  [SDK and application responsibilities](architecture/sdk-business-boundary.md),
  [embedding the core](../crates/mesh-talk-core/README.md).
- **Data flow** — [Communication channels](architecture/communication-channels.md),
  [attachment transfer](architecture/attachment-transfer.md),
  [linked devices](architecture/multi-device-sync-design.md), [bounded group sync](architecture/bounded-sync.md).
- **Runtime** — [Events](architecture/event-driven-design.md),
  [scheduled work](architecture/scheduled-work.md), [performance budgets](performance-requirements.md),
  [shared runtime design](architecture/shared-runtime-design.md),
  [client and post-office architecture](architecture/shared-client-office-architecture.md),
  [native Android design and account linking](architecture/android-client-design.md),
  [internal APK build](architecture/android-client-design.md#build-the-rust-library-into-the-apk).

## Requirements and readiness

These guides describe goals, constraints and acceptance criteria. Check the
[capability index](implementation-status.md) for implementation and verification status.

- [Mobile architecture decisions](requirements/mobile-architecture-decisions.md),
  [Android readiness](requirements/android-client-readiness.md),
  [background service](requirements/background-service-requirements.md).
- [Messaging bridges](requirements/messaging-bridge-requirements.md),
  [remote control](requirements/remote-control-requirements.md),
  [plugins](requirements/plugin-requirements.md), [Mesh Music](requirements/music-player-requirements.md).
- [Security requirements](requirements/security-requirements.md),
  [current security posture](ARCHITECTURE.md#8-security-posture-summary),
  [vulnerability reporting](../SECURITY.md).

## Contributor workflow and design

- **Plan a change** — [Contributing](../.github/CONTRIBUTING.md), [maintenance checklist](development/maintenance-checklist.md),
  [reliability guide](ai-coding-reliability.md), [development conventions](development/conventions.md),
  [visual system](../frontend/DESIGN.md).
- **Maintain documentation** — [Writing and ownership](development/documentation-guidelines.md),
  [help publication](development/help-system.md), [screenshots](screenshots/README.md).
- **Review and merge** — [Git conventions](development/git-workflow.md),
  [completion criteria](development/completion-criteria.md), [PR merge flow](development/pr-merge-flow.md).

## Validation and evaluation

- Select checks with the [testing workflow](testing-feedback-loop.md) and
  [platform validation guide](development/platform-validation.md). See the
  [testing guidelines](development/testing-guidelines.md) and [script catalog](../scripts/README.md).
- Find reusable suites and prompts in the [evaluation registry](evals/README.md).
  See also [fuzz targets](../fuzz/README.md) and [channel release rehearsal](development/channel-release-rehearsal.md).
- Review [quality gates](quality-gates.md), [CI maintenance](ci-maintenance.md)
  and [local build retention](development/build-retention.md).

## Technical component index

Use this index to find the implementation boundary and its maintained design
reference. The [module map](architecture/module-boundaries.md) describes ownership across
features. The [quality gates](quality-gates.md) and
[feedback loop](testing-feedback-loop.md) explain how to find applicable checks.

| Component                                                  | Start in source                                                                                                                                                                                                                     | Design and review                                                                                                                                                                                       |
| ---------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Wire formats and shared foundations                        | [Protocol crate](../crates/mesh-talk-protocol/src/lib.rs), [core crate](../crates/mesh-talk-core/Cargo.toml)                                                                                                                        | [SDK and business boundary](architecture/sdk-business-boundary.md)                                                                                                                                      |
| Account and device identity, encryption and trust          | [Identity core](../crates/mesh-talk-core/src/identity/mod.rs), [secure transport](../crates/mesh-talk-core/src/transport/channel.rs)                                                                                                | [Crypto architecture](ARCHITECTURE.md#2-crypto--identity-identity-transport-ratchet-dm-channel), [peer trust](features/peer-trust.md), [privacy](features/privacy-controls.md)                          |
| Discovery, routes and connection lifecycle                 | [Discovery service](../crates/mesh-talk-core/src/discovery/service.rs), [inbound serving](../crates/mesh-talk-core/src/node/serving.rs)                                                                                             | [Topology and route selection](network/network-topologies.md), [routed discovery](network/routed-network-discovery.md), [native Bluetooth](network/native-bluetooth.md)                                 |
| Direct and group communication, receipts and attachments   | [Delivery runtime](../crates/mesh-talk-core/src/node/delivery_runtime.rs), [file consent](../crates/mesh-talk-core/src/node/file_consent.rs)                                                                                        | [Communication contracts](network-design-reference.md), [group reception](features/group-conversation-reception.md), [forwarding](features/message-forwarding.md)                                       |
| Signed event history and linked-device synchronization     | [Account synchronization](../crates/mesh-talk-core/src/node/account_sync.rs), [account documents](../crates/mesh-talk-core/src/node/account_documents/mod.rs)                                                                       | [Multi-device sync](architecture/multi-device-sync-design.md), [bounded sync](architecture/bounded-sync.md)                                                                                             |
| Post-office custody, federation and retention              | [Post-office core](../crates/mesh-talk-core/src/postoffice/mod.rs)                                                                                                                                                                  | [Federation](network/post-office-federation.md), [mailbox metadata privacy](network/post-office-metadata-privacy.md), [relay service](post-office-release.md)                                           |
| Encrypted profile storage, expiry and recovery             | [Profile storage](../crates/mesh-talk-core/src/storage/profile.rs), [expiry](../crates/mesh-talk-core/src/node/expiry_policy.rs), [recovery](../crates/mesh-talk-core/src/node/recovery.rs)                                         | [Storage replay](ARCHITECTURE.md#storage-replay-and-query-budgets), [backup and recovery](features/backup-recovery.md), [Favorites lifecycle](features/favorites.md)                                    |
| History projection and search                              | [Transcript repository](../crates/mesh-talk-core/src/node/transcript_repository/mod.rs), [search core](../crates/mesh-talk-core/src/node/search.rs), [explicit remote history](../crates/mesh-talk-core/src/node/remote_history.rs) | [Local message search](ARCHITECTURE.md#local-message-search), [remote history](help/topics/history.md#load-older-group-messages)                                                                        |
| Desktop session, owner-scoped IPC and settings             | [Desktop app](../src-tauri/src/lib.rs), [runtime admission](../src-tauri/src/runtime_admission.rs), [app lock](../src-tauri/src/app_lock.rs), [settings](../src-tauri/src/settings.rs)                                              | [Process and layers](ARCHITECTURE.md#1-process--layers), [settings](features/settings.md), [privacy](features/privacy-controls.md)                                                                      |
| Renderer state, calling and screen sharing                 | [Chat store](../frontend/src/store/chat.ts), [call store](../frontend/src/store/calls.ts)                                                                                                                                           | [Frontend architecture](ARCHITECTURE.md#5-frontend-frontend), [call signaling and media](network-design-reference.md#f-calls-live-signaling-and-separate-media), [visual system](../frontend/DESIGN.md) |
| Linked device preferences and receipts                     | [Linked device sync](../frontend/src/lib/linkedDevices/)                                                                                                                                                                            | [Multi-device sync](architecture/multi-device-sync-design.md)                                                                                                                                           |
| Group voice                                                | [Voice store and media routes](../frontend/src/store/groupVoice/)                                                                                                                                                                   | [Module boundaries](architecture/module-boundaries.md#2-feature-owners-and-shared-decisions)                                                                                                            |
| Event subscriptions, scheduled work and runtime retirement | [Runtime work](../crates/mesh-talk-core/src/node/runtime_work.rs), [desktop runtime bootstrap](../src-tauri/src/runtime_bootstrap.rs)                                                                                               | [Events](architecture/event-driven-design.md), [scheduled work](architecture/scheduled-work.md), [performance limits](performance-requirements.md)                                                      |
| Operational logs and resource diagnostics                  | [Logger](../src-tauri/src/logger/mod.rs), [diagnostics](../src-tauri/src/diagnostics.rs), [headless CLI](../crates/mesh-talk-core/src/bin/mesh-talk-node.rs)                                                                        | [Logging and diagnostic exports](ARCHITECTURE.md#operational-logging-and-diagnostic-exports), [performance requirements](performance-requirements.md)                                                   |
| Local agent access, bot hosts and MCP                      | [Desktop integration owner](../src-tauri/src/integrations.rs), [integration crate](../crates/mesh-talk-integrations/Cargo.toml), [MCP crate](../crates/mesh-talk-mcp/Cargo.toml)                                                    | [Bot integrations](features/bot-integrations.md)                                                                                                                                                        |
| Temporary LAN review                                       | [Review host](../src-tauri/src/lan_review.rs)                                                                                                                                                                                       | [LAN review lifecycle and admission](features/lan-review.md)                                                                                                                                            |
| Image QR, stickers and customization                       | [QR worker](../frontend/src/features/chat/imageQr.worker.ts), [sticker renderer](../frontend/src/features/chat/stickers/StickerThumb.tsx), [linked packs](../frontend/src/lib/linkedDevices/customizationPacks.ts)                                   | [Module ownership](architecture/module-boundaries.md), [pack format and distribution](features/customization-packs.md)                                                                                  |
| Desktop shortcuts, tray and visibility                     | [Screenshot shortcuts](../src-tauri/src/screenshot_shortcuts.rs), [tray](../src-tauri/src/tray.rs), [native visibility](../src-tauri/src/window_visibility.rs)                                                                      | [Settings](features/settings.md), [platform validation](development/platform-validation.md)                                                                                                             |
| Validation, build, installers and updates                  | [Workspace manifest](../Cargo.toml), [build entry points](../Makefile), [release version tooling](../scripts/release/version.mjs)                                                                                                   | [CI maintenance](ci-maintenance.md), [native platform validation](development/platform-validation.md), [updates and installer budgets](updates.md), [build retention](development/build-retention.md)   |

### Review priorities

- **Search and diagnostics:** Preserve the current ownership and measure the
  specific costs identified in [search](ARCHITECTURE.md#search-implementation-and-review)
  and [logging](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
  before choosing changes.
- **Protocol and shared foundations:** Keep compatibility and business policy
  with their current owners. Use a real external consumer and compatibility
  evidence to justify moving another responsibility across the
  [SDK boundary](architecture/sdk-business-boundary.md).
- **Delivery, retention and scheduled work:** Assess changes against the existing
  recovery and admission contracts. Use a reproduced storage, idle-resource or
  delivery regression before restructuring these paths.
- **Desktop and renderer:** Check the owner and the affected lifecycle first.
  Use native platform evidence for window, tray and media changes and measure
  cross-platform resource use before evaluating a shell replacement.
