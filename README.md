<p align="center">
  <img src="src-tauri/icons/icon.png" width="80" height="80" alt="">
</p>

<h1 align="center">Mesh-Talk</h1>

<p align="center">
  <strong>Chat and share files on your local network, even when the internet goes down.</strong>
</p>

<p align="center">
  <a href="https://octopusgarage.github.io/mesh-talk/#download"><strong>Download Mesh-Talk</strong></a>
  &nbsp; · &nbsp; <a href="https://octopusgarage.github.io/mesh-talk/help/">User guide</a>
  &nbsp; · &nbsp; <a href="https://octopusgarage.github.io/mesh-talk/">Website</a>
  &nbsp; · &nbsp; <a href="#build-from-source">Build from source</a>
</p>

Mesh-Talk is an open-source, decentralized LAN messenger for **macOS, Windows and Linux**.
Each person creates a local account. As long as your devices can reach each
other on the LAN, you can chat and share files without internet access or a
central server. Direct messages, group chats and file transfers are end-to-end
encrypted by default. Across subnets or offices, Mesh-Talk uses existing
network routes.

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
| Group chat | Reply, mention a teammate, search past conversations or save messages with notes. |
| File sharing | Send a folder and resume an interrupted transfer from an available source. |
| Voice and video | Call a contact or host a group voice meeting. |
| Disappearing messages | Set an expiry timer that starts when you send a message. Exported copies may survive. |
| Customization | Install themes, avatars and stickers from the Marketplace and use them offline. |

[Browse the Marketplace](https://octopusgarage.github.io/marketplace/)

## Install

Choose the stable installer for each computer’s operating system and processor.

| macOS | Windows | Linux |
| --- | --- | --- |
| Open the DMG and drag Mesh-Talk to Applications. | Run the EXE installer or deploy the MSI. | Install the DEB or RPM package, or run the AppImage. |

[Verify a download](SECURITY.md#verifying-a-download)

## Send your first message

> [!IMPORTANT]
> Keep your account password safe. Mesh-Talk has no online password reset.

1. On each computer, open Mesh-Talk and choose **Create identity** to create a local account.
2. Connect both computers to the same LAN. Open the other person's conversation
   from the sidebar and choose **Verify contact**. Compare the full safety numbers
   in person or over another trusted channel before marking the contact verified.
3. Send a message. To try a file, open the paperclip menu and leave
   **Encrypted transfer** selected. Ask the recipient to open the file.

If the sidebar is empty, [check local discovery](https://octopusgarage.github.io/mesh-talk/help/find-people.html).

<p align="center">
  <a href="site/screenshots/app-verification@2x.webp"><img src="site/screenshots/app-verification.webp" width="48%" alt="Compare a contact’s safety numbers before verifying their identity"></a>
  <a href="site/screenshots/themes@2x.webp"><img src="site/screenshots/themes.webp" width="48%" alt="Appearance settings with a choice of installed themes"></a>
</p>

## When a teammate goes offline

Two computers on the same LAN can keep chatting if the internet goes down.
If a teammate shuts down their computer, they can catch up later as long as
a reachable source still has the messages.

- **Group history.** Suppose you share a drawing and close your laptop. An
  authorized group member who received it and enabled sharing can supply the
  message if they still have it and its keys. To download the drawing, the
  recipient must approve the transfer and reach a source that still has the file.
- **Offline delivery.** An optional peer-operated post office can hold encrypted
  messages for up to 30 days, subject to capacity. The recipient must connect
  before the copy expires. Storage alone does not confirm delivery.
- **Linked computers.** Choose what to sync. History and attachments require a
  direct connection to a linked device that still has the data.

## Connecting offices

For direct chat, the two computers must be able to reach each other.
For a trusted post-office bridge, the post offices need a reachable path
between them. Mesh-Talk cannot create a VPN or connect isolated networks.
See the [network guide](https://octopusgarage.github.io/mesh-talk/help/routed-networks.html).

## Security and privacy

**Encryption protects message content. It does not hide every connection.**
Direct peers and post offices can see the addresses of devices that connect
to them. A relay can also observe timing and traffic volume. Public discovery
can reveal your display name and device identity on the LAN.

Keep **Encrypted transfer** on for private files. If you explicitly choose
**Unencrypted transfer**, network observers and post offices may read file
contents and names. Local history is encrypted at rest, but files you export
are readable at their destination.

[Privacy controls](https://octopusgarage.github.io/mesh-talk/help/privacy.html) ·
[Security policy and private reporting](SECURITY.md)

## Bots and local agents

Search the manual through MCP without a chat account. For messaging, use a
scoped bot or MCP client, or grant a [local agent](https://octopusgarage.github.io/mesh-talk/help/local-agent-access.html)
access to selected conversations on an unlocked desktop. Sending grants do
not expose chat history.

## Build from source

Install stable Rust, Node.js 22.12+ with npm, Python 3.11+, GNU Make and the
[platform prerequisites](docs/operations/deployment-guide.md#prerequisites).

```bash
git clone https://github.com/OctopusGarage/mesh-talk.git
cd mesh-talk
make dev
make tauri-dev
```

`make dev` installs dependencies and contributor hooks. `make tauri-dev` starts the
desktop app. To package a build, run `make tauri-build` and look in `target/release/bundle/`.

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

## Architecture and repository map

The desktop app and headless node share a Rust core. Devices discover each other
through signed announcements on the LAN. Authorized peers synchronize
signed, content-addressed events. Synchronization depends on retained data
and available paths.

[Explore the architecture](https://octopusgarage.github.io/mesh-talk/architecture/)

| Area | Where to start |
| --- | --- |
| Protocol and node | [Wire formats](crates/mesh-talk-protocol/), [messaging core and CLI](crates/mesh-talk-core/) |
| Desktop | [Tauri host](src-tauri/), [React client](frontend/src/), [browser tests](frontend/e2e/) |
| Phone and web | [Phone client](pwa/), [shared web protocol](packages/web-protocol/), [site](site/) |
| Post offices | [Native installers and container](services/native-post-office/), [public service](services/public-post-office/) |
| Integrations | [Local grants and bot host](crates/mesh-talk-integrations/), [MCP adapter](crates/mesh-talk-mcp/) |
| Build and verification | [Make targets](Makefile), [scripts](scripts/README.md), [Git hooks](hooks/), [fuzz targets](fuzz/), [CI](.github/workflows/) |
| Documentation | [Guides and component index](docs/README.md), [in-app help](docs/help/), [site and help builder](tools/help/) |

For the current scope and its limits, see [implementation status](docs/implementation-status.md).
The [glossary](docs/glossary.md) defines the terms used throughout the project.

## Contributing

Start with the [contributor guide](.github/CONTRIBUTING.md) and the
[documentation map](docs/README.md). Run `make test-plan` to see which tests
your changes affect, then `make test-changed` to run them.
