<p align="center">
  <img src="src-tauri/icons/128x128.png" width="80" height="80" alt="">
</p>

<h1 align="center">Mesh-Talk</h1>

<p align="center">
  <strong>Chat and share files on your local network, even when the internet goes down.</strong>
</p>

<p align="center">
  <a href="https://github.com/OctopusGarage/mesh-talk/releases/latest"><strong>Download Mesh-Talk</strong></a>
  &nbsp; · &nbsp; <a href="docs/help/README.md">User guide</a>
  &nbsp; · &nbsp; <a href="https://octopusgarage.github.io/mesh-talk/">Website</a>
  &nbsp; · &nbsp; <a href="https://octopusgarage.github.io/mesh-talk/zh-hans/" lang="zh-Hans">简体中文</a>
  &nbsp; · &nbsp; <a href="#build-from-source">Build from source</a>
</p>

Mesh-Talk is an open-source, decentralized LAN messenger for **macOS, Windows and Linux**.
Built with Rust and Tauri, it uses local accounts and peer-to-peer (P2P) connections.
On a LAN where devices can reach each other, direct messages, group chats and file
sharing are end-to-end encrypted by default. No internet connection or central
server is required. Across subnets or offices, Mesh-Talk uses existing network
routes such as [Tailscale or EasyTier](docs/help/topics/routed-networks.md)
or a trusted bridge over a reachable path.

<p align="center">
  <a href="site/screenshots/app-conversations@2x.webp">
    <img src="site/screenshots/app-conversations@2x.webp" width="900" alt="Mesh-Talk desktop app showing demo data with contacts on the left and a group conversation and message composer on the right">
  </a>
</p>

<p align="center">
  <a href="https://github.com/OctopusGarage/mesh-talk/releases"><img src="https://img.shields.io/github/v/release/OctopusGarage/mesh-talk?sort=semver&amp;style=flat-square&amp;color=16786c" alt="Latest release"></a>
  <a href="https://github.com/OctopusGarage/mesh-talk/actions/workflows/ci.yml"><img src="https://github.com/OctopusGarage/mesh-talk/actions/workflows/ci.yml/badge.svg" alt="Build and test status"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-16786c?style=flat-square" alt="MIT license"></a>
</p>

## What can I do with Mesh-Talk?

| Feature | What to try |
| --- | --- |
| [Serverless LAN chat](docs/help/topics/offline-office.md) | Disconnect the internet uplink and keep chatting on the office LAN. |
| [Encrypted group chat](docs/help/topics/channels.md) | Invite teammates and recover missed messages from eligible members. |
| [P2P file transfer](docs/help/topics/send-files.md) | Share a folder in a conversation and resume from an available source. |
| [Offline messaging](docs/help/topics/post-offices.md) | Let a peer-operated post office hold encrypted messages for later pickup. |
| [Multi-device sync](docs/help/topics/link-devices.md) | Link another computer and choose what to sync. |
| [Disappearing messages](docs/help/topics/delivery.md) | Set an expiry measured from sending. Exported copies may survive. |
| [Voice and video calls](docs/help/topics/calls.md) | Call a contact or host a group voice meeting. |
| [Custom stickers](docs/CUSTOMIZATION_PACKS.md) | Install a sticker pack and use it offline. |

## Install

Choose the [latest stable release](https://github.com/OctopusGarage/mesh-talk/releases/latest)
for each computer's operating system and processor.

| macOS | Windows | Linux |
| --- | --- | --- |
| Open the DMG and drag Mesh-Talk to Applications. | Run the EXE installer or deploy the MSI. | Install the DEB or RPM package, or run the AppImage. |

[Verify a download](SECURITY.md#verifying-a-download) ·
[Updates and release channels](docs/updates.md) ·
[Choose an interface language](docs/help/topics/language.md)

## Send your first message

1. On each computer, open Mesh-Talk and choose [**Create identity**](docs/help/topics/first-run.md). Each person
   creates a local account. Keep the password safe. There is no online password reset.
2. Connect both computers to the same LAN. Open the other person's conversation
   from the sidebar and choose **Verify contact**. Compare the full safety numbers
   in person or over another trusted channel before marking the contact verified.
3. Send a message. To try a file, open the paperclip menu and leave
   **Encrypted transfer** selected. Ask the recipient to open the file.

If the sidebar is empty, [check local discovery](docs/help/topics/find-people.md).
If you are setting up an office, [test with the internet disconnected](docs/help/topics/offline-office.md).

## When a teammate goes offline

An internet outage and an offline recipient are different situations.
Two reachable computers can chat directly during an outage. If a teammate’s
computer is off, someone needs to retain the message until they return.

Imagine you post a drawing in a group. A colleague receives it, you close your
laptop, and a third teammate comes online later. **Your colleague can supply
the missing message** if they're reachable, authorized to share and still
have the message and keys. The file can resume from an eligible source that
still has the bytes, subject to the recipient's approval. A file card alone
doesn't mean the download finished.

[Group history recovery](docs/help/topics/channels.md#share-retained-history) ·
[Resumable transfers](docs/help/topics/send-files.md) ·
[Message status](docs/help/topics/delivery.md)

| When you need to… | How it works |
| --- | --- |
| [Reach another office](docs/help/topics/routed-networks.md) | Use an existing route or opt into a trusted post-office bridge. Mesh-Talk cannot create a VPN or make an unreachable network reachable. |
| [Leave a message for later](docs/help/topics/post-offices.md) | An optional peer-operated post office can hold recipient-encrypted messages for up to 30 days, subject to capacity. The recipient must reach it before the copy expires. Storage alone does not confirm delivery. |
| [Use a second computer](docs/help/topics/link-devices.md) | Link the device and choose what to sync. History and attachments require an eligible direct connection to a linked device that still has the data. Post offices can't replace that source. |

## In a conversation

- **Keep work together.** Reply, mention a teammate, search a conversation or
  [save related messages with notes](docs/help/topics/favorites.md). You can
  keep a separate copy of a favorite attachment before clearing the chat.
- **Talk live.** Start a [voice or video call](docs/help/topics/calls.md) in a direct chat
  or join a group voice meeting. Calls need a live media path.
  Group voice supports up to eight devices when everyone supports the updated
  key exchange, or four in compatibility mode. Both limits include your device.
- **Make it yours.** Save individual stickers or install themes, avatar libraries
  and sticker packs from the [Marketplace](https://octopusgarage.github.io/marketplace/).
  Installed packs work offline. [Create a pack](https://octopusgarage.github.io/marketplace/studio/)
  or [host your own](docs/CUSTOMIZATION_PACKS.md).

<p align="center">
  <a href="site/screenshots/app-verification@2x.webp"><img src="site/screenshots/app-verification.webp" width="48%" alt="Compare a contact’s safety numbers before verifying their identity"></a>
  <a href="site/screenshots/themes@2x.webp"><img src="site/screenshots/themes.webp" width="48%" alt="Appearance settings with a choice of installed themes"></a>
</p>

## Security and privacy

**Encryption protects message content. It does not hide every connection.**
Direct peers and post offices can see the addresses of devices that connect
to them. A relay can also observe timing and traffic volume. Public discovery
can reveal your display name and device identity on the LAN.

Keep **Encrypted transfer** on for private files. If you explicitly choose
**Unencrypted transfer**, network observers and post offices may read file
contents and names. Local history is encrypted at rest, but files you export
are readable at their destination.

[Verify a contact](docs/help/topics/verify-contact.md) ·
[Privacy controls](docs/privacy-controls.md) ·
[Relay metadata](docs/post-office-metadata-privacy.md) ·
[Known limitations and private reporting](SECURITY.md)

## Bots and local agents

[Search the manual through MCP](tools/help/README.md) without connecting to a
chat account. To send messages, use a [scoped bot or MCP client](docs/bot-integrations.md)
or grant a [local agent](docs/help/topics/local-agent-access.md) access to selected
conversations on an unlocked desktop. Sending grants do not expose chat history.

## Build from source

Install stable Rust, Node.js 22.12+ with npm, Python 3.11+, GNU Make and the
[platform prerequisites](specifications/deployment_guide.md#prerequisites).

```bash
git clone https://github.com/OctopusGarage/mesh-talk.git
cd mesh-talk
make dev
make tauri-dev
```

`make dev` installs dependencies and contributor hooks. `make tauri-dev` starts the
desktop app. To [package a build](specifications/deployment_guide.md), run
`make tauri-build` and look in `target/release/bundle/`.

<details>
<summary><strong>Run a headless node</strong></summary>

Create a private password file at `~/.mesh-talk/alice/password` before the first
launch. Restrict access to the user running the node.

```bash
cargo run -p mesh-talk-core --bin mesh-talk-node -- \
  --keystore ~/.mesh-talk/alice/device.keystore \
  --password-file ~/.mesh-talk/alice/password \
  --name Alice
```

</details>

<details>
<summary><strong>Architecture and repository map</strong></summary>

The desktop app and headless node share a Rust core. Devices discover each other
through signed announcements on the LAN. Authorized peers synchronize
signed, content-addressed events. Synchronization depends on retained data
and available paths.

[![Desktop, headless node and optional post offices](docs/architecture-overview.svg)](docs/architecture-overview.svg)

| Source | Responsibility |
| --- | --- |
| [Protocol](crates/mesh-talk-protocol/) | Wire formats and compatibility |
| [Core](crates/mesh-talk-core/) | Identity, transport, encrypted messaging, sync and the node CLI |
| [Integrations](crates/mesh-talk-integrations/) and [MCP](crates/mesh-talk-mcp/) | Scoped messaging grants, bot host and adapters |
| [Desktop](src-tauri/) and [frontend](frontend/) | Tauri 2 shell, React UI and Playwright tests |

[Architecture](docs/ARCHITECTURE.md) · [Network design](docs/network-design-reference.md) · [Network topologies](docs/network-topologies.md) ·
[Communication channels](docs/communication-channels.md) · [Module boundaries](docs/module-boundaries.md) ·
[Glossary](CONTEXT.md)

</details>

## Contributing

Start with the [contributor guide](CONTRIBUTING.md) and the
[documentation map](docs/README.md). Run `make test-plan` to see which tests
your changes affect, then `make test-changed` to run them. See the
[validation guide](docs/testing-feedback-loop.md) for broader checks.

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

[Roadmap](docs/roadmap.md) · [Code of conduct](CODE_OF_CONDUCT.md) ·
[Report a vulnerability privately](SECURITY.md#reporting-a-vulnerability) · [MIT license](LICENSE)
