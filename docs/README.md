# Documentation

Start with the task table below. For design decisions, see the [decision log](decisions.md);
for deferred work, see the [roadmap](roadmap.md). When changing a feature, use the
[maintenance checklist](maintenance-checklist.md) to identify affected surfaces and the
[documentation guidelines](DOCUMENTATION_GUIDELINES.md) to choose where to write.

| I want to…                                    | Start here                                                   | Continue with                                                                                                                                    |
| --------------------------------------------- | ------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------ |
| Install or try the desktop app                | [Project overview](../README.md)                             | [Install and update](updates.md) · [Troubleshooting](../specifications/troubleshooting_guide.md)                                                 |
| Read conversations or resolve missing history | [User guide](help/README.md)                                 | [Group reception](group-conversation-reception.md) · [Message delivery](help/topics/delivery.md) · [Files](help/topics/send-files.md)            |
| Link devices or recover an account            | [Linked devices](help/topics/link-devices.md)                | [Backup and recovery](backup-recovery.md) · [Settings](settings.md)                                                                              |
| Connect a bot or local assistant              | [Bot integrations](bot-integrations.md)                      | [Public documentation MCP](../tools/help/README.md)                                                                                              |
| Add messaging or synchronization to a feature | [Choose a communication channel](communication-channels.md) | [Module ownership](module-boundaries.md) · [SDK ownership](sdk-business-boundary.md) |
| Connect peers across networks                 | [Network architecture baseline](network-design-reference.md) | [Current topologies](network-topologies.md) · [Routed discovery](routed-network-discovery.md) · [Relay privacy](post-office-metadata-privacy.md) |
| Rehearse native Bluetooth links               | [Native Bluetooth](native-bluetooth.md)                     | Experimental macOS BLE transport, pinned encrypted echo, and required physical-device evidence.                                                   |
| Run a headless node or relay                  | [Deployment](../specifications/deployment_guide.md)          | [Relay releases](post-office-release.md)                                                                                                         |
| Understand or change the protocol             | [Architecture](ARCHITECTURE.md)                              | [Domain glossary](../CONTEXT.md) · [DDD conventions](domain-design.md) · [Testing feedback loop](testing-feedback-loop.md)                       |
| Understand how attachments move and recover | [Attachment transfer architecture](attachment-transfer.md) | [File controls](help/topics/send-files.md) · [Custody contracts](network-design-reference.md#ordinary-file-custody) |
| Contribute to the desktop app                 | [Contributing](../CONTRIBUTING.md)                           | [Visual system](../frontend/DESIGN.md) · [Customization packs](CUSTOMIZATION_PACKS.md)                                                           |
| Implement or review a reliable change         | [AI coding reliability guide](ai-coding-reliability.md)      | [Module ownership](module-boundaries.md) · [Testing feedback loop](testing-feedback-loop.md)                                                     |
| Design for low resource use                   | [Performance requirements](performance-requirements.md)      | [Module ownership](module-boundaries.md) · [Network budgets](network-design-reference.md#8-resource-budgets-compatibility-and-performance)       |
| Merge a pull request | [PR merge flow](pr-merge-flow.md) | Candidate checks, squash merge, main verification and release |
| Keep CI fast and reliable                     | [CI maintenance](ci-maintenance.md)                           | [Documentation-only PR scope](ci-maintenance.md#documentation-only-pr-scope) · [Testing feedback loop](testing-feedback-loop.md) · [Quality gates](quality-gates.md) |
| Review security or past validation            | [Security policy](../SECURITY.md)                            | [Architecture security posture](ARCHITECTURE.md#8-security-posture-summary) · [Validation and evaluation](#validation-and-evaluation)            |

For menu locations and everyday tasks, start with the [user guide](help/README.md).
The [help system guide](help-system.md) explains offline reading, publication and
the read-only [documentation MCP](../tools/help/README.md).

## Technical component index

Use this index to find the implementation boundary and its maintained design
reference. The [module map](module-boundaries.md) describes ownership across
features. The [quality gates](quality-gates.md) and
[feedback loop](testing-feedback-loop.md) explain how to find applicable checks.

| Component                                                  | Start in source                                                                                                                                                                                                                     | Design and review                                                                                                                                                                                       |
| ---------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Wire formats and shared foundations                        | [Protocol crate](../crates/mesh-talk-protocol/src/lib.rs), [core crate](../crates/mesh-talk-core/Cargo.toml)                                                                                                                        | [SDK and business boundary](sdk-business-boundary.md)                                                                                                                                                   |
| Account and device identity, encryption and trust          | [Identity core](../crates/mesh-talk-core/src/identity/mod.rs), [secure transport](../crates/mesh-talk-core/src/transport/channel.rs)                                                                                                | [Crypto architecture](ARCHITECTURE.md#2-crypto--identity-identity-transport-ratchet-dm-channel), [peer trust](peer-trust.md), [privacy](privacy-controls.md)                                            |
| Discovery, routes and connection lifecycle                 | [Discovery service](../crates/mesh-talk-core/src/discovery/service.rs), [inbound serving](../crates/mesh-talk-core/src/node/serving.rs)                                                                                             | [Topology and route selection](network-topologies.md), [routed discovery](routed-network-discovery.md), [native Bluetooth](native-bluetooth.md)                                                         |
| Direct and group communication, receipts and attachments   | [Delivery runtime](../crates/mesh-talk-core/src/node/delivery_runtime.rs), [file consent](../crates/mesh-talk-core/src/node/file_consent.rs)                                                                                        | [Communication contracts](network-design-reference.md), [group reception](group-conversation-reception.md), [forwarding](message-forwarding.md)                                                         |
| Signed event history and linked-device synchronization     | [Account synchronization](../crates/mesh-talk-core/src/node/account_sync.rs), [account documents](../crates/mesh-talk-core/src/node/account_documents/mod.rs)                                                                       | [Multi-device sync](multi-device-sync-design.md), [bounded sync](bounded-sync.md)                                                                                                          |
| Post-office custody, federation and retention              | [Post-office core](../crates/mesh-talk-core/src/postoffice/mod.rs)                                                                                                                                                                  | [Federation](post-office-federation.md), [mailbox metadata privacy](post-office-metadata-privacy.md), [relay service](post-office-release.md)                                                           |
| Encrypted profile storage, expiry and recovery             | [Profile storage](../crates/mesh-talk-core/src/storage/profile.rs), [expiry](../crates/mesh-talk-core/src/node/expiry_policy.rs), [recovery](../crates/mesh-talk-core/src/node/recovery.rs)                                         | [Storage replay](ARCHITECTURE.md#storage-replay-and-query-budgets), [backup and recovery](backup-recovery.md), [Favorites lifecycle](favorites.md)                                                      |
| History projection and search                              | [Transcript repository](../crates/mesh-talk-core/src/node/transcript_repository/mod.rs), [search core](../crates/mesh-talk-core/src/node/search.rs), [explicit remote history](../crates/mesh-talk-core/src/node/remote_history.rs) | [Local message search](ARCHITECTURE.md#local-message-search), [remote history](help/topics/history.md#load-older-group-messages)                                                                                      |
| Desktop session, owner-scoped IPC and settings             | [Desktop app](../src-tauri/src/lib.rs), [runtime admission](../src-tauri/src/runtime_admission.rs), [app lock](../src-tauri/src/app_lock.rs), [settings](../src-tauri/src/settings.rs)                                              | [Process and layers](ARCHITECTURE.md#1-process--layers), [settings](settings.md), [privacy](privacy-controls.md)                                                                                        |
| Renderer state, calling and screen sharing                 | [Chat store](../frontend/src/store/chat.ts), [call store](../frontend/src/store/calls.ts)                                                                                                                                           | [Frontend architecture](ARCHITECTURE.md#5-frontend-frontend), [call signaling and media](network-design-reference.md#f-calls-live-signaling-and-separate-media), [visual system](../frontend/DESIGN.md) |
| Event subscriptions, scheduled work and runtime retirement | [Runtime work](../crates/mesh-talk-core/src/node/runtime_work.rs), [desktop runtime bootstrap](../src-tauri/src/runtime_bootstrap.rs)                                                                                               | [Events](event-driven-design.md), [scheduled work](scheduled-work.md), [performance limits](performance-requirements.md)                                                                                |
| Operational logs and resource diagnostics                  | [Logger](../src-tauri/src/logger/mod.rs), [diagnostics](../src-tauri/src/diagnostics.rs), [headless CLI](../crates/mesh-talk-core/src/bin/mesh-talk-node.rs)                                                                        | [Logging and diagnostic exports](ARCHITECTURE.md#operational-logging-and-diagnostic-exports), [performance requirements](performance-requirements.md)                                                   |
| Local agent access, bot hosts and MCP                      | [Desktop integration owner](../src-tauri/src/integrations.rs), [integration crate](../crates/mesh-talk-integrations/Cargo.toml), [MCP crate](../crates/mesh-talk-mcp/Cargo.toml)                                                    | [Bot integrations](bot-integrations.md)                                                                                                                                                                 |
| Temporary LAN review                                       | [Review host](../src-tauri/src/lan_review.rs)                                                                                                                                                                                       | [LAN review lifecycle and admission](lan-review.md)                                                                                                                                                     |
| Image QR, stickers and customization                       | [QR worker](../frontend/src/features/chat/imageQr.worker.ts), [sticker renderer](../frontend/src/features/chat/StickerThumb.tsx), [linked packs](../frontend/src/lib/linkedCustomizationPacks.ts)                                   | [Module ownership](module-boundaries.md), [pack format and distribution](CUSTOMIZATION_PACKS.md)                                                                                                        |
| Desktop shortcuts, tray and visibility                     | [Screenshot shortcuts](../src-tauri/src/screenshot_shortcuts.rs), [tray](../src-tauri/src/tray.rs), [native visibility](../src-tauri/src/window_visibility.rs)                                                                      | [Settings](settings.md), [platform validation](platform-validation.md)                                                                                                                                  |
| Validation, build, installers and updates                  | [Workspace manifest](../Cargo.toml), [build entry points](../Makefile), [release version tooling](../scripts/release/version.mjs)                                                                                                   | [CI maintenance](ci-maintenance.md), [native platform validation](platform-validation.md), [updates and installer budgets](updates.md), [build retention](build-retention.md)                           |

### Review priorities

- **Search and diagnostics:** Preserve the current ownership and measure the
  specific costs identified in [search](ARCHITECTURE.md#search-implementation-and-review)
  and [logging](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
  before choosing changes.
- **Protocol and shared foundations:** Keep compatibility and business policy
  with their current owners. Use a real external consumer and compatibility
  evidence to justify moving another responsibility across the
  [SDK boundary](sdk-business-boundary.md).
- **Delivery, retention and scheduled work:** Assess changes against the existing
  recovery and admission contracts. Use a reproduced storage, idle-resource or
  delivery regression before restructuring these paths.
- **Desktop and renderer:** Check the owner and the affected lifecycle first.
  Use native platform evidence for window, tray and media changes and measure
  cross-platform resource use before evaluating a shell replacement.

## Current product and architecture

| Doc                                                                       | What it covers                                                                                                                                                             |
| ------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [`README.md`](../README.md)                                               | Project overview, install, quick start.                                                                                                                                    |
| [`PROJECT.md`](../PROJECT.md)                                             | Top-level context pointer for AI tools / new contributors.                                                                                                                 |
| [`CONTEXT.md`](../CONTEXT.md)                                             | Canonical domain glossary — identity, conversations, networking, acceptance and delivery.                                                                                  |
| [`docs/domain-design.md`](domain-design.md)                               | DDD vocabulary, reference index, identifier translations and conventions for code and docs.                                                                                |
| [`docs/ARCHITECTURE.md`](ARCHITECTURE.md)                                 | Authoritative technical reference — crypto, event log + sync, transport, discovery, post office, build/test/CI.                                                            |
| [`docs/mesh-drive.md`](mesh-drive.md) | Personal files, group access, explicit post office publications and encrypted replicas. |
| [Mesh Music requirements](music-player-requirements.md) | Proposed optional player for local music, authorized Drive streaming and shared playlists. |
| [`docs/attachment-transfer.md`](attachment-transfer.md) | Shared attachment lifecycle, encryption and PlainTcp adapters, source scheduling, custody, resume and native I/O. |
| [`docs/routed-network-discovery.md`](routed-network-discovery.md)         | Optional routed discovery over existing Tailscale, EasyTier or manually supplied addresses, identity boundary, route selection, and release checks.                        |
| [`docs/network-design-reference.md`](network-design-reference.md)         | Network Topology and Communication Architecture: principles, module contracts, settings, 34 illustrated scenarios, resource limits and acceptance evidence.                |
| [`docs/network-topologies.md`](network-topologies.md)                     | Network/data planes, switch matrix, LAN/Tailscale/federation diagrams, synchronization paths, and evidence limits.                                                         |
| [Mobile architecture decisions](mobile-architecture-decisions.md) | Browser node alternatives, failure modes, acceptance matrix and [Android readiness](android-client-readiness.md). |
| [Shared clients and post offices](shared-client-office-architecture.md)    | Target roles, portable Rust and TypeScript boundaries, duplex WSS, account recovery and migration checkpoints.                                                               |
| [`docs/post-office-federation.md`](post-office-federation.md)             | Equal-relay trust manifest, enrollment/revocation, boot-service deployment, compatibility, and bounded discovery.                                                          |
| [`docs/post-office-metadata-privacy.md`](post-office-metadata-privacy.md) | Opaque relay mailboxes, visible routing metadata, security limits, and compatibility.                                                                                      |
| [`docs/post-office-release.md`](post-office-release.md)                   | Signed headless relay release archives and Linux GHCR container deployment.                                                                                                |
| [`docs/post-office-macos-service.md`](post-office-macos-service.md)       | mac2015 relay service paths, Intel build, first install, update, and health commands.                                                                                      |
| [`docs/post-office-windows-service.md`](post-office-windows-service.md)   | Windows relay Scheduled Task, secure install, update, health, and LAN tests.                                                                                               |
| [`docs/backup-recovery.md`](backup-recovery.md)                           | Manual encrypted backup, offline restore, recovery key handling, and coverage limits.                                                                                      |
| [`docs/channel-release-rehearsal.md`](channel-release-rehearsal.md)       | Repeatable channel replica scale, old-binary compatibility, and physical LAN release checks.                                                                               |
| [`docs/updates.md`](updates.md)                                           | Stable/Nightly selection, verified downloads, native installation, canonical product-version ownership, reviewed release/next-target automation, and publication recovery. |
| [`docs/favorites.md`](favorites.md)                                       | Independent saved message collections, grouped capture, searchable personal notes, retention and linked-device permissions.                                                |
| [`docs/settings.md`](settings.md)                                         | Seven category pages, automatic saving, permission dependencies, local retention confirmation and settings ownership.                                                      |
| [`docs/privacy-controls.md`](privacy-controls.md)                         | Privacy presets, app lock, protected messages, invisible mode, hidden contacts, and limits.                                                                                |
| [`specifications/TODO.md`](../specifications/TODO.md)                     | Current capability index, deliberate design boundaries and separately unverified acceptance cases.                                                                         |

The [group reception guide](group-conversation-reception.md) owns ordering, unread
tracking, catch-up notifications and local recovery observations. For embedding
the UI-free protocol core, see the [core crate guide](../crates/mesh-talk-core/README.md).

[Profiles and contact verification](peer-trust.md) explains automatic profile
signatures, immutable account creation metadata and private relationship evidence.

## Bots and local agents

[Bot integrations](bot-integrations.md) explains the dedicated headless bot host,
the desktop local-agent switch and self-describing loopback HTTP API, scoped CLI
credentials and local MCP tools. Text/reply sending is implemented; interactive
subscriptions and incoming HTTP webhooks are later stages.

## Contributor workflow and design

[Capability index](../specifications/TODO.md) lists implemented behavior and links to its owning guides.

| Doc                                                                                           | What it covers                                                                                                 |
| --------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------- |
| [`AGENTS.md`](../AGENTS.md)                                                                   | Repository guidelines for AI agents / contributors — structure, build/test commands, conventions.              |
| [Plugin requirements](plugin-requirements.md) | Deferred design for optional applications, marketplace distribution and compatibility. |
| [`docs/event-driven-design.md`](event-driven-design.md)                                      | Event catalog, listener registration, lifecycle, recovery, and scheduling design.                               |
| [`docs/scheduled-work.md`](scheduled-work.md)                                                | Scheduled-work owners, registration contracts, retry, recovery, and lifecycle verification.                    |
| [`docs/performance-requirements.md`](performance-requirements.md)                             | Low-power resource budgets, demand-driven work, bounded retention and performance regression evidence.         |
| [`docs/ai-coding-reliability.md`](ai-coding-reliability.md)                                   | Risk-triggered coding and review rules, deadlock prevention, failure-path evidence and continuous improvement. |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md)                                                       | How to set up, build, test, and submit changes.                                                                |
| [`docs/module-boundaries.md`](module-boundaries.md)                                           | Maintained feature owners, reuse seams, sidebar modules and coordination rules for parallel development.       |
| [`specifications/development_conventions.md`](../specifications/development_conventions.md)   | Coding standards, naming, error handling, performance, cross-platform conventions.                             |
| [`specifications/testing_guidelines.md`](../specifications/testing_guidelines.md)             | Test placement, focused commands and evidence by layer.                             |
| [`docs/testing-feedback-loop.md`](testing-feedback-loop.md)                                   | Focused local test commands, module boundaries, and full-gate triggers.                                        |
| [`docs/ci-maintenance.md`](ci-maintenance.md)                                                 | CI cost and reliability decisions, safe reuse, coverage-preserving refactoring and regression prevention.      |
| [`docs/build-retention.md`](build-retention.md)                                               | Shared build archives, compiler-cache budget, worktree discovery, and cleanup coordination.                    |
| [`specifications/git_standards.md`](../specifications/git_standards.md)                       | Conventional-commit format, scopes, and GPG signing / hook enforcement.                                        |
| [`specifications/task_completion_criteria.md`](../specifications/task_completion_criteria.md) | Definition of done — the `check-health.sh` gate + docs/security requirements.                                  |
| [`scripts/README.md`](../scripts/README.md)                                                   | Script entry points, CI globs, manual real-machine rigs, and maintenance tools.                                |
| [`fuzz/README.md`](../fuzz/README.md)                                                         | Current protocol fuzz targets, scope, and local commands.                                                      |
| [`frontend/DESIGN.md`](../frontend/DESIGN.md)                                                 | Current native-direction visual system and interaction rules.                                                  |
| [`docs/screenshots/README.md`](screenshots/README.md)                                         | How current demo screenshots are captured and shared with the site.                                            |
| [`docs/CUSTOMIZATION_PACKS.md`](CUSTOMIZATION_PACKS.md)                                       | ZIP pack format, Pack Studio, local installation, and GitHub Pages marketplace publishing.                     |
| [`docs/DOCUMENTATION_GUIDELINES.md`](DOCUMENTATION_GUIDELINES.md)                             | Audience, source-of-truth rules, writing standards, and documentation review checklist.                        |
| [`docs/maintenance-checklist.md`](maintenance-checklist.md)                                   | Cross-surface maintenance inventory, change triggers, alignment review and unresolved follow-ups.              |

[Temporary LAN review](lan-review.md) owns browser link scope, authorization,
and the desktop listener lifecycle.

[Message forwarding](message-forwarding.md) owns selection, source admission,
batch retry and merged chat-record behavior.

## Design boundaries

[Independent background service and multiple clients](background-service-requirements.md)
covers future requirements for headless operation, agent access, custom
clients and embedding the communication engine in another application.
The [shared runtime design](shared-runtime-design.md) maps those requirements
to component ownership, distribution options and staged release gates.

[Personal messaging bridges](messaging-bridge-requirements.md) covers proposed
access to selected conversations through third-party chat applications.

[Personal messaging and synchronization](multi-device-sync-design.md) retains the
product contract and distinguishes proposed private-state and authority extensions
from current behavior. The architecture and feature guides own shipped behavior. Completed first-release
audits and implementation steps remain in Git history.

## Validation and evaluation

The [evaluation registry](evals/README.md) owns reusable cases, suites and prompts.
[Platform validation](platform-validation.md) distinguishes backend, native,
browser and model evidence. Keep generated reports, screenshots from investigations
and completed-work logs in ignored local output or PR/CI artifacts. Git history
retains retired records without presenting them as current documentation.

| Doc                                                                                               | What it covers                                                        |
| ------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------- |
| [`docs/evals/tray-menu-ai-eval-suite.json`](evals/tray-menu-ai-eval-suite.json)                   | Source evaluation cases for native tray and utility dialog ownership. |
| [`docs/evals/README.md`](evals/README.md)                                                         | Stable AI eval and smoke cases.                                       |
| [`docs/evals/ai-eval-suite.json`](evals/ai-eval-suite.json)                                       | Machine-readable AI evaluation suite.                                 |
| [`docs/evals/linked-device-sync-ai-eval-suite.json`](evals/linked-device-sync-ai-eval-suite.json) | Model-backed linked-device review cases.                              |
| [`docs/evals/module-coverage.json`](evals/module-coverage.json)                                   | Module coverage inventory used by the AI evaluation harness.          |
| [`docs/evals/prompts/agent-contract-evaluator.md`](evals/prompts/agent-contract-evaluator.md)     | Evaluator prompt for agent-contract verdicts.                         |
| [`docs/evals/prompts/ui-ux-review.md`](evals/prompts/ui-ux-review.md)                             | UI review prompt used with screenshot evidence.                       |
| [`docs/quality-gates.md`](quality-gates.md)                                                       | Review, mutation, and release evidence requirements.                  |
| [`docs/platform-validation.md`](platform-validation.md)                                           | Backend, native, and browser evidence boundaries.                     |

## Operations and deployment

| Doc                                                                                     | What it covers                                                                                           |
| --------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| [`specifications/deployment_guide.md`](../specifications/deployment_guide.md)           | Building/running the desktop app and the headless / post-office node on macOS, Windows, Linux.           |
| [`specifications/platform_permissions.md`](../specifications/platform_permissions.md)   | Per-platform entitlements, networking (UDP multicast 224.0.0.167:47474), notifications, at-rest secrets. |
| [`specifications/troubleshooting_guide.md`](../specifications/troubleshooting_guide.md) | Diagnosing discovery, connection, delivery, build, and platform issues.                                  |

## Security

| Doc                                                                                     | What it covers                                                                                                       |
| --------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| [`docs/security-requirements.md`](security-requirements.md)                             | Proposed privacy guarantees, threat model, priorities and acceptance criteria for future work.                       |
| [`SECURITY.md`](../SECURITY.md)                                                         | Vulnerability-reporting policy and supported versions.                                                               |
| [`docs/ARCHITECTURE.md` § Security posture](ARCHITECTURE.md#8-security-posture-summary) | Crypto primitives, domain separation, forward secrecy, and known limitations by design.                              |
| [`docs/evals/prompts/independent-review.md`](evals/prompts/independent-review.md)       | Clone-and-review steps plus a copyable English prompt for an evidence-based AI-assisted security and product review. |
| [`CODE_OF_CONDUCT.md`](../CODE_OF_CONDUCT.md)                                           | Community conduct expectations.                                                                                      |
