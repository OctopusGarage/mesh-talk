# Mesh-Talk

**Open-source, decentralized desktop messaging for local-first teams.**

Mesh-Talk is a cross-platform messenger for **macOS, Windows, and Linux** that
prioritizes direct peer communication, end-to-end encryption, and resilience
without a mandatory central server.

[![Release](https://img.shields.io/github/v/release/OctopusGarage/mesh-talk?sort=semver)](https://github.com/OctopusGarage/mesh-talk/releases)
[![CI](https://github.com/OctopusGarage/mesh-talk/actions/workflows/ci.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-287260.svg)](LICENSE)
[![Platform: macOS | Windows | Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-000000?logo=linux&logoColor=white)](#install)

[Project site](https://octopusgarage.github.io/mesh-talk/) ·
[Download](https://github.com/OctopusGarage/mesh-talk/releases) ·
[User guide](docs/help/README.md) ·
[Marketplace](https://octopusgarage.github.io/marketplace/) ·
[Technical documentation](docs/README.md)

<p align="center">
  <a href="site/screenshots/app-conversations@2x.webp">
    <img src="site/screenshots/app-conversations@2x.webp" width="860"
         alt="Mesh-Talk showing a group conversation, contact list and message composer">
  </a>
</p>
<p align="center"><sub>Default desktop appearance · Demo data. Click to open full resolution.</sub></p>

## Quick Start (30 seconds)

1. Install from [GitHub Releases](https://github.com/OctopusGarage/mesh-talk/releases).
2. Create a local account on each device.
3. Verify safety numbers before relying on contact identity.
4. Start chatting on the same LAN, or configure routed/post-office paths.

## Why Mesh-Talk

- **No mandatory central messaging server** for same-LAN communication.
- **End-to-end encrypted messaging and file transfer** with identity verification.
- **Cross-network operation** through existing routes or trusted post-office bridges.
- **Offline delivery options** through eligible peer-operated post offices.
- **Account-level multi-device sync** with explicit retention and availability boundaries.

If you need a practical overview first, start with:
[Offline office setup](docs/help/topics/offline-office.md) ·
[Cross-network setup](docs/help/topics/routed-networks.md) ·
[Post-office delivery](docs/help/topics/post-offices.md)

## What You Can Do

| Capability | What it gives you | Details |
| --- | --- | --- |
| Direct encrypted chat | One-to-one and group messaging across reachable peers | [Delivery model](docs/help/topics/delivery.md) |
| Local-first file exchange | Encrypted file cards + content transfer with resume semantics | [Send files](docs/help/topics/send-files.md) |
| Group history recovery | Returning members can recover retained history from authorized peers | [Group recovery](docs/help/topics/channels.md#share-retained-history) |
| Identity assurance | Safety-number verification for contacts | [Privacy & verification](docs/help/topics/privacy.md) |
| Local productivity features | Replies, reactions, mentions, favorites, search, drafts, mute controls | [User guide](docs/help/README.md) |
| Optional calls (experimental) | Direct voice/video and group voice meetings across reachable sites (up to eight devices using shared routes, or four in WebRTC compatibility mode) | [Calls](docs/help/topics/calls.md) |
| Scoped bot/agent sending | Local integrations can send to explicitly granted chats only | [Bot integrations](docs/bot-integrations.md) |

## Install

1. Download your OS/CPU package from
   [GitHub Releases](https://github.com/OctopusGarage/mesh-talk/releases).
2. Install with the platform package below.
3. Create a local account and verify contact safety numbers before relying on identity.

| Platform | Install |
| --- | --- |
| macOS | Open the DMG and drag Mesh-Talk to Applications. |
| Windows | Run the EXE installer, or use the MSI for managed installation. |
| Linux | Install DEB/RPM or run the AppImage. |

Release assets include checksums, signatures, and provenance notes. Use
[install and update guide](docs/updates.md) for detailed platform behavior,
channels (Stable/Nightly), and troubleshooting.

Interface languages include English, Spanish, Portuguese, Japanese, Korean,
Simplified Chinese, Traditional Chinese, and Cantonese. Change language in
**Settings → Appearance & language → Language**. See
[language preferences](docs/help/topics/language.md).

## Operational Model (Important)

Mesh-Talk is designed around explicit network and retention boundaries:

- **Same LAN:** automatic signed multicast discovery + direct encrypted links.
- **Different LANs:** reachable routed paths or opt-in post-office bridge setup.
- **Recipient offline:** eligible post offices can hold encrypted events
  (capacity-limited, up to 30 days).
- **Group recovery:** requires another authorized member with sharing enabled and
  retained required data/keys.
- **Account sync:** requires reachable eligible source device and retained source data;
  relay custody is not a substitute for direct account sync.

For diagrams and constraints, see
[network topology guide](docs/network-topologies.md) and
[network architecture baseline](docs/network-design-reference.md).

## Security and Privacy

Mesh-Talk uses per-device identities and authenticated encrypted transport:

- Device identities: **Ed25519** (signing) + **X25519** (key agreement)
- Transport: **Noise** authenticated encryption
- Direct messaging: **Double Ratchet**
- Channels: sender-key ratchet epochs on membership changes
- Local data: encrypted at rest

Read exact guarantees and limits in:
[Security posture](docs/ARCHITECTURE.md#8-security-posture-summary) ·
[Post-office metadata privacy](docs/post-office-metadata-privacy.md)

## Automation and AI Integrations

- Search the manual through the
  [documentation MCP endpoint](tools/help/README.md).
- Send messages from scoped local tooling via the
  [MCP server/CLI integration](docs/bot-integrations.md).
- Use the desktop loopback API for authorized assistant sending through your
  unlocked local account: [Local agent access](docs/help/topics/local-agent-access.md).

Messaging grants are scoped and do **not** expose chat history.

## Screenshots

<p align="center">
  <a href="site/screenshots/app-verification@2x.webp">
    <img src="site/screenshots/app-verification@2x.webp" width="420"
         alt="Mesh-Talk safety-number verification dialog">
  </a>
  <a href="site/screenshots/themes@2x.webp">
    <img src="site/screenshots/themes@2x.webp" width="420"
         alt="Mesh-Talk appearance settings with installable themes">
  </a>
</p>
<p align="center"><sub>Left: safety-number verification · Right: optional themes. Click to open full resolution.</sub></p>

## Marketplace and Customization

Mesh-Talk supports optional customization packs (themes, avatar libraries,
sticker packs), including offline use after installation.

- Browse and install: [Marketplace](https://octopusgarage.github.io/marketplace/)
- Build and validate packs in browser: [Pack Studio](https://octopusgarage.github.io/marketplace/studio/)
- Pack format and hosting: [Customization packs guide](docs/CUSTOMIZATION_PACKS.md)

## Build from Source

Prerequisites:

- Rust (stable)
- Node.js 22.12+ with npm
- Python 3.11+
- GNU Make
- Platform prerequisites from
  [deployment guide](specifications/deployment_guide.md#prerequisites)

```bash
git clone https://github.com/OctopusGarage/mesh-talk.git
cd mesh-talk
make dev
make tauri-dev
```

- `make dev` installs locked dependencies and contributor hooks.
- `make tauri-dev` runs the desktop app in development mode.
- `make tauri-build` creates production bundles under `target/release/bundle/`.

For source packaging and release-specific behavior:
[deployment guide](specifications/deployment_guide.md).

### Run headless node (optional)

Before first launch, create a password file (private permissions recommended):

```bash
cargo run -p mesh-talk-core --bin mesh-talk-node -- \
  --keystore ~/.mesh-talk/alice/device.keystore \
  --password-file ~/.mesh-talk/alice/password \
  --name Alice
```

## Architecture at a Glance

Desktop app, headless node, and scoped local agents share the same UI-free Rust core.
Optional post offices provide custody for offline recipients.

[![Architecture overview](docs/architecture-overview.svg)](docs/architecture-overview.svg)

Primary references:

- [Architecture reference](docs/ARCHITECTURE.md)
- [Communication channels](docs/communication-channels.md)
- [Module boundaries](docs/module-boundaries.md)
- [Domain glossary](CONTEXT.md)

## Repository Layout

| Path | Responsibility |
| --- | --- |
| `crates/mesh-talk-protocol/` | App-owned compatibility formats |
| `crates/mesh-talk-core/` | UI-free protocol core + `mesh-talk-node` CLI |
| `crates/mesh-talk-integrations/` | Scoped local messaging service + bot/admin CLI |
| `crates/mesh-talk-mcp/` | MCP adapter for messaging tools |
| `src-tauri/` | Desktop shell and IPC commands |
| `frontend/` | React UI and Playwright tests |
| `docs/`, `specifications/` | Architecture, operations, standards |

## Develop and Validate

Use focused checks while iterating; run broader gates before merge:

```bash
make test                        # Rust workspace tests
make e2e                         # Multi-process backend scenarios
(cd frontend && npm run e2e)     # Playwright desktop UI scenarios
./scripts/check-health.sh        # CI-equivalent health gate
```

Contributor workflow and validation policy:
[CONTRIBUTING.md](CONTRIBUTING.md) ·
[Testing feedback loop](docs/testing-feedback-loop.md) ·
[Repository documentation map](docs/README.md)

<details>
<summary>Build, quality and security badges</summary>

[![UI E2E](https://github.com/OctopusGarage/mesh-talk/actions/workflows/e2e-ui.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/e2e-ui.yml)
[![Backend E2E](https://github.com/OctopusGarage/mesh-talk/actions/workflows/e2e-backend.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/e2e-backend.yml)
[![Sanitizers](https://github.com/OctopusGarage/mesh-talk/actions/workflows/sanitizers.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/sanitizers.yml)
[![Fuzz](https://github.com/OctopusGarage/mesh-talk/actions/workflows/fuzz.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/fuzz.yml)
[![Mutation sample](https://github.com/OctopusGarage/mesh-talk/actions/workflows/mutants.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/mutants.yml)
[![Gitleaks](https://github.com/OctopusGarage/mesh-talk/actions/workflows/gitleaks.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/gitleaks.yml)
[![Scorecard](https://github.com/OctopusGarage/mesh-talk/actions/workflows/scorecard.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/scorecard.yml)
[![OpenSSF Scorecard](https://api.securityscorecards.dev/projects/github.com/OctopusGarage/mesh-talk/badge)](https://scorecard.dev/viewer/?uri=github.com/OctopusGarage/mesh-talk)
[![codecov](https://codecov.io/gh/OctopusGarage/mesh-talk/branch/main/graph/badge.svg)](https://codecov.io/gh/OctopusGarage/mesh-talk)
[![Rust](https://img.shields.io/badge/Rust-2024-000000?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)](https://tauri.app/)
[![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)](https://react.dev/)
[![DeepWiki](https://img.shields.io/badge/DeepWiki-docs-8A2BE2)](https://deepwiki.com/OctopusGarage/mesh-talk)

</details>

## Community

- Security reports: [SECURITY.md](SECURITY.md)
- Conduct: [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)
- License: [MIT](LICENSE)
