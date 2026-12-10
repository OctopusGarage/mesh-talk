# Mesh-Talk

**An open-source, decentralized LAN messenger for macOS, Windows and Linux.**

Mesh-Talk sends end-to-end encrypted direct messages, group chats and files
between reachable devices. On the same LAN, it works without internet access
or a central messaging server. Connect across subnets or offices using existing
routes, or configure trusted peer-operated relays over reachable paths.
[Cross-network setup](docs/help/topics/routed-networks.md)

An optional relay can hold encrypted messages while the recipient is offline.
A returning group member can also recover missed history directly from another
reachable, authorized member with sharing enabled and the required messages
and keys, even if the original sender is offline.
[How group recovery works](docs/help/topics/channels.md#share-retained-history)

[![Release](https://img.shields.io/github/v/release/OctopusGarage/mesh-talk?sort=semver)](https://github.com/OctopusGarage/mesh-talk/releases)
[![CI](https://github.com/OctopusGarage/mesh-talk/actions/workflows/ci.yml/badge.svg)](https://github.com/OctopusGarage/mesh-talk/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/License-MIT-287260.svg)](LICENSE)
[![platform: macOS | Windows | Linux](https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux-000000?logo=linux&logoColor=white)](#build-from-source)

[Project site](https://octopusgarage.github.io/mesh-talk/) ·
[Download](https://github.com/OctopusGarage/mesh-talk/releases) ·
[User guide](docs/help/README.md) ·
[Marketplace](https://octopusgarage.github.io/marketplace/) ·
[Technical documentation](docs/README.md)

<p align="center">
  <a href="site/screenshots/app-conversations@2x.webp">
    <img src="site/screenshots/app-conversations@2x.webp" width="860"
         alt="Mesh-Talk in its default dark appearance, showing a group conversation, contact list and message composer">
  </a>
</p>
<p align="center"><sub>Default desktop appearance · Demo data. Click the screenshot to view it at full resolution.</sub></p>

Open **Help** in the app for offline search, or read the [user guide](docs/help/README.md).
Your own assistant can query the same public manual through the
[documentation MCP](tools/help/README.md).

## Communication without a central dependency

- **Keep office group chat working during an internet outage.** Windows, macOS
  and Linux coworkers can use private group channels and exchange encrypted
  files while their devices can still reach each other on the office LAN.
  Each coworker needs the desktop app and a local account. No central messaging
  server is required. [Set up and test an offline office](docs/help/topics/about-mesh-talk.md#can-our-office-keep-group-chat-working-when-the-internet-goes-down)
- **Chat between offices and leave messages for offline colleagues.** Connect
  sites over an existing reachable route or configured, trusted post-office
  bridges. When the recipient is offline, an eligible post office can hold
  encrypted messages until pickup, subject to capacity and a 30-day maximum age.
  See [cross-site setup](docs/help/topics/routed-networks.md) and
  [offline delivery](docs/help/topics/post-offices.md).
- **Sync missed group messages after the sender goes offline.** A returning
  member can catch up directly from another reachable, authorized group member
  that permits sharing and still holds the required messages and keys. That
  member can also supply retained file chunks. See [group history
  sharing](docs/help/topics/channels.md#share-retained-history).
- **Continue after reconnection.** Peers reconcile missing events and approved file
  transfers can resume from available content. A message or file card, complete file
  contents and recipient confirmation remain distinct outcomes.
- **Synchronize your own devices.** Link certified devices to one account and choose
  which history, file cards and attachment contents synchronize. This needs a reachable
  eligible device and retained source data; a relay does not replace direct account sync.

For technical discussions, send a [multiline code snippet](docs/help/topics/delivery.md#send-a-code-snippet)
that preserves indentation and lets recipients copy the code. Conversations also
support replies, reactions, mentions and local search. Send a short
[encrypted voice note](docs/help/topics/send-files.md#send-a-voice-message)
when a live call is inconvenient. On macOS, [extract text from a chat
image](docs/help/topics/send-files.md#copy-text-from-an-image) using Apple Vision.
Collect a discussion in [searchable Favorites](docs/help/topics/favorites.md#save-one-message-or-a-discussion),
[continue a text draft on a linked device](docs/help/topics/history.md#keep-an-unfinished-message),
or [mute a group while keeping personal mentions eligible for alerts](docs/help/topics/notifications.md#mute-a-group).
For sensitive text or images, [require verification to reveal the
message](docs/help/topics/privacy.md#send-a-message-with-concealed-content).
[Experimental calls](docs/help/topics/calls.md) support direct voice and video calls
and [LAN group voice meetings](docs/help/topics/calls.md#group-voice-meetings)
for up to four participating devices. Calls require live signaling and media paths.
During a connected direct call, [invite a coworker to a whiteboard and export a PNG](docs/help/topics/calls.md#sketch-together-on-a-whiteboard).
[Bots and local agents](docs/bot-integrations.md) can send to explicitly approved
conversations without chat-history access.

<table>
  <tr>
    <td><a href="site/screenshots/app-verification@2x.webp"><img src="site/screenshots/app-verification@2x.webp" alt="Mesh-Talk contact verification dialog showing safety numbers" width="420"></a></td>
    <td><a href="site/screenshots/themes@2x.webp"><img src="site/screenshots/themes@2x.webp" alt="Mesh-Talk appearance settings showing optional installed themes" width="420"></a></td>
  </tr>
  <tr>
    <td align="center"><sub>Compare safety numbers with a contact.</sub></td>
    <td align="center"><sub>Optional themes, installed separately.</sub></td>
  </tr>
</table>

## Marketplace

Choose light, dark or OLED, or install a theme with custom colors and chat
wallpapers. Browse the [Marketplace](https://octopusgarage.github.io/marketplace/),
subscribe to a third-party HTTPS catalog, or import a local ZIP. Installed themes,
avatar libraries and sticker packs work offline. New stickers travel as encrypted
images, so the recipient can view the delivered artwork without installing the pack.
[Pack Studio](https://octopusgarage.github.io/marketplace/studio/) builds and
validates ZIPs locally in the browser. See [creating packs and hosting a
marketplace](docs/CUSTOMIZATION_PACKS.md).

## Connect an AI assistant or automation

An external assistant can search the [public manual over MCP](tools/help/README.md).
For messaging, a [separate local MCP server or CLI](docs/bot-integrations.md)
lets a script or headless bot post text and replies to explicitly granted chats
and check send acceptance. The [desktop loopback HTTP API](docs/help/topics/local-agent-access.md)
lets an assistant send through your running, unlocked account to selected contacts
or groups. These messaging grants do not expose chat history.

## Install and start talking

1. Download the archive for your OS and CPU from
   [GitHub Releases](https://github.com/OctopusGarage/mesh-talk/releases). The app starts
   without optional visual packs or animated sticker assets. Install packs later
   from the marketplace or a local ZIP.
2. Unzip the archive and install the app using the platform package below.
3. Create a local account on each person's device. On the same LAN, peers should appear
   through automatic discovery. Verify a contact's safety number before relying on that
   identity. If a peer does not appear, open **Connection → Diagnostics**.

| Platform | Install                                                            |
| -------- | ------------------------------------------------------------------ |
| macOS    | Open the DMG and drag Mesh-Talk to Applications.                   |
| Windows  | Run the EXE installer, or use the MSI for managed installation.    |
| Linux    | Install the DEB or RPM for your distribution, or run the AppImage. |

Release archives include checksums, signatures, and build provenance instructions on the
release page. Current macOS and Windows installers do not carry commercial OS signing,
so first launch may need the platform's usual downloaded-app confirmation. The app's
**About → Check for updates** action checks on demand. Eligible installations offer
**Update and restart**; other installations offer a manual download. Stable is the default update channel; opt into Nightly
in About to try recent main-branch builds without waiting for an official release. See the [install and update guide](docs/updates.md)
for platform steps and the [troubleshooting guide](specifications/troubleshooting_guide.md)
for connection issues.

The interface supports English, Spanish, Portuguese, Japanese, Korean, Simplified
Chinese, Traditional Chinese and Cantonese. Change it in
**Settings → Appearance & language → Language**; see [language preferences](docs/help/topics/language.md).
The website offers the same choices. Help articles are currently written in English.

### Build from source

Install stable Rust, Node.js 22.12+ with npm, Python 3.11+, GNU Make, and the
[Tauri prerequisites](specifications/deployment_guide.md#prerequisites) for your
platform. On Windows, run the Make commands in Git Bash with Make and Python
available on `PATH`. Then:

```bash
git clone https://github.com/OctopusGarage/mesh-talk.git
cd mesh-talk
make dev
make tauri-dev
```

`make dev` prepares locked Rust and frontend dependencies and configures contributor
hooks. On macOS it also installs a per-user [build-cache cleanup schedule](docs/build-retention.md).
The Tauri CLI comes from those local dependencies; no global `cargo-tauri`
installation is needed. `make tauri-dev` runs the development app with hot reload
and keeps its terminal open; it does not install the app.

To install a source build on macOS without Developer ID credentials, use the
[local macOS package command](specifications/deployment_guide.md#local-macos-source-package),
then open the generated DMG and drag the app to Applications. On Windows or Linux,
run `make tauri-build` instead of `make tauri-dev` and install the EXE/MSI or
DEB/RPM/AppImage under `target/release/bundle/`. The first build can take several
minutes. The UI-free Rust core also runs as a headless node, with a separate profile directory for each instance.
Before the first launch, create `~/.mesh-talk/alice/password` as a private file
containing one nonempty line. On Unix, give the directory mode `0700` and the
password file mode `0600`.

```bash
cargo run -p mesh-talk-core --bin mesh-talk-node -- \
  --keystore ~/.mesh-talk/alice/device.keystore --password-file ~/.mesh-talk/alice/password --name Alice
```

For post-office flags, service
deployment, and release builds, follow the
[deployment guide](specifications/deployment_guide.md).

Source builds identify themselves as the next target's `-dev` build. Product versions have
one Cargo owner; manual release preparation, immutable Nightlies and reviewed next-target updates
follow the [version and release lifecycle](docs/updates.md#version-ownership-and-lifecycle).

Bots and local AI agents can send through scoped credentials. See the
[bot integration guide](docs/bot-integrations.md) for desktop and headless setup.

## Architecture at a glance

The desktop app, headless node and scoped local agents share one UI-free Rust
protocol core. Devices communicate directly; peer-operated post offices provide
an optional delivery path when recipients are offline.

[![Architecture overview showing the desktop and local automation using a shared Rust core, direct peer connections, and optional encrypted post-office custody](docs/architecture-overview.svg)](docs/architecture-overview.svg)

See the [architecture reference](docs/ARCHITECTURE.md) for module ownership,
protocol mechanisms and trust boundaries.

## How messages travel

1. **Discover.** Devices announce signed identities over UDP multicast on the LAN. A
   manually supplied address or an existing routed network can introduce a distant peer.
2. **Connect.** Peers authenticate an encrypted Noise connection. Direct messages use a
   Double Ratchet; group channels use per-sender key ratchets.
3. **Sync and recover.** Devices reconcile bounded, signed, content-addressed conversation
   events. A reconnecting group member can catch up through another authorized member
   with retained history and sharing enabled. Eligible retained file contents have
   separate receiving and availability conditions.
4. **Deliver later.** If the recipient is offline, an available post office can hold
   recipient-encrypted events until they return. An opt-in bridge can introduce peers
   across sites, using existing network routes.

| Connection        | What happens                                              | Practical limit                                                  |
| ----------------- | --------------------------------------------------------- | ---------------------------------------------------------------- |
| Same LAN          | Automatic discovery and a direct connection               | Multicast and firewall rules must allow the peers to meet.       |
| Different LANs    | Existing routed discovery or an opt-in post-office bridge | Mesh-Talk does not create a VPN or join IP subnets.              |
| Recipient offline | A post office stores encrypted events for later delivery  | Mailboxes are capacity-limited and expire after at most 30 days. |

A post office cannot read DM content by relaying it. It sees the IP address and authenticated
identity of each directly connected device. Uploads and retrievals for the same mailbox can
help it infer which devices communicate. It is
an optional delivery path; equal trusted relays can exchange signed presence and encrypted
mailboxes over reachable paths. The
[network topology guide](docs/network-topologies.md) explains which paths support
messages, files, and calls. The [architecture reference](docs/ARCHITECTURE.md) describes
the protocol and its trust boundaries in detail. The
[network architecture baseline](docs/network-design-reference.md) brings together the
communication model, module responsibilities, settings and illustrated scenarios.

## Security and privacy

Each device has its own Ed25519 signing identity and X25519 key agreement identity.
Transport is authenticated with Noise; direct messages use the Double Ratchet, while
channels rotate sender-key epochs as membership changes. Local stores are encrypted at
rest. Compare safety numbers with contacts when identity assurance matters.

Encryption does not hide every connection or routing detail. Expiring messages are a
local retention control: recipients can copy content or modify their clients, and older
clients do not enforce the expiry frame. For the exact limits, see the
[security posture](docs/ARCHITECTURE.md#8-security-posture-summary) and
[post-office metadata guide](docs/post-office-metadata-privacy.md).

## Develop and contribute

| Directory                        | What lives there                                                                    |
| -------------------------------- | ----------------------------------------------------------------------------------- |
| `crates/mesh-talk-protocol/`     | Application-owned identity, discovery, event and mailbox compatibility formats.     |
| `crates/mesh-talk-core/`         | Identity, transport, discovery, event sync, messaging, files, post office, and CLI. |
| `crates/mesh-talk-integrations/` | Scoped local messaging service and dedicated bot/admin CLI.                         |
| `crates/mesh-talk-mcp/`          | Local MCP adapter for agent messaging tools.                                        |
| `src-tauri/`                     | Desktop shell, session state, and IPC commands.                                     |
| `frontend/`                      | React interface and Playwright UI tests.                                            |
| `docs/` and `specifications/`    | Architecture, operation guides, test evidence, and conventions.                     |

The core is independent of the desktop UI. Use affected tests during development;
the commands below cover broader validation. See [CONTRIBUTING.md](CONTRIBUTING.md)
for PR requirements and the [testing feedback loop](docs/testing-feedback-loop.md)
for focused test selection:

```bash
make test                        # Rust workspace tests
make e2e                         # Multi-process backend scenarios
(cd frontend && npm run e2e)     # Playwright desktop UI scenarios
./scripts/check-health.sh        # CI-equivalent health gate
```

The [documentation map](docs/README.md) points to feature and operations guides.
For setup, ownership and review conventions, read [CONTRIBUTING.md](CONTRIBUTING.md).

<details>
<summary>Build, security and project checks</summary>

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

Report vulnerabilities privately through [SECURITY.md](SECURITY.md). Contributions follow
the [code of conduct](CODE_OF_CONDUCT.md). Mesh-Talk is released under the
[MIT License](LICENSE).
