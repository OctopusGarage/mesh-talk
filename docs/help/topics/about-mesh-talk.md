# About Mesh-Talk

Mesh-Talk is an open-source, decentralized LAN messenger for macOS, Windows and Linux. People on a reachable local network can use local accounts to exchange end-to-end-encrypted messages and files without internet access or a central messaging server.

## Can I sync missed group messages from another member after the sender goes offline?

Yes. Suppose Alice sends a group message while Carol is offline. Bob, another group member, receives it. When Carol reconnects to the LAN, she can recover Alice's message from Bob even if Alice has quit Mesh-Talk. This direct exchange works without a post office.

Carol must be authorized to read the message. Bob's device must be reachable, have sharing enabled, and still hold the required message and keys. If no eligible copy is reachable, Carol must wait. A recovered file card does not guarantee that the file contents are still available. See [group history and sharing settings](channels.md).

## Do I need an account or an internet connection?

You create a local account on your computer. No email address, phone number or cloud identity provider is required. Linked devices can share an account; an account and a device are different identities.

Messaging works without internet access when the participating computers share a reachable local network. Guest Wi-Fi isolation, firewalls and separate network segments can prevent communication. Offline operation does not mean every disconnected recipient can immediately receive a message.

Read [Start using Mesh-Talk](first-run.md), [Find people on your network](find-people.md) and [Linked devices](link-devices.md).

## Can two offices chat over an existing network and leave messages for offline colleagues?

Yes, with a suitable existing route or a configured post-office bridge. Routed discovery can use existing Tailscale, EasyTier or manually supplied reachable addresses. Mesh-Talk does not automatically join separate IP networks or provide a vendor-operated global directory.

If colleagues work different shifts, an eligible post office can accept an encrypted message while the sender is online and hold it for later pickup. The recipient needs a reachable office that still holds the message. Seeing someone in the roster does not prove that a message was delivered. Read [Connect across networks](routed-networks.md) and [Understand message delivery](delivery.md).

## Are servers or relays required?

Reachable devices can communicate directly. Optional peer-operated post offices can temporarily hold encrypted events while a recipient is offline. They are actual running nodes, even though no central vendor service is required.

Offline delivery depends on eligible post offices, connectivity, capacity and retained events. It is not guaranteed permanent storage. Relay custody is not recipient delivery or a read receipt. Calls and direct device synchronization have separate reachability requirements. Read [Post offices](post-offices.md).

## What does encryption protect?

Messages and files are end-to-end encrypted. Direct messages use a Double Ratchet and channels use per-sender keys. Post offices cannot read message plaintext, but may observe routing metadata. Encryption does not hide all connection information or prevent a recipient from retaining content.

Verify contacts through a separate trusted channel and choose local screen and visibility controls for your situation. Read [Verify a contact](verify-contact.md), [Privacy controls](privacy.md) and [File availability](send-files.md).

## Which platforms and features are supported?

The desktop app supports macOS, Windows and Linux. It provides direct messages, channels, file sharing, linked devices and optional offline custody. Its protocol core is Rust; the desktop app uses Tauri and React. Check published release assets for available packages and platform requirements.

[Download and release notes](https://github.com/OctopusGarage/mesh-talk/releases)

## Can a file transfer resume after the sender disconnects?

An approved attachment transfer can resume when the missing bytes are available again. For a group attachment, another reachable member with sharing enabled, the required keys and retained contents can supply those bytes. With a configured post office, the sender can leave after the office has accepted the needed contents. A visible file card alone is insufficient. Read [Send and receive files](send-files.md).

## Can I keep chat history on two computers without a cloud account?

Yes. Link the computers to the same account and choose whether to synchronize history, file cards and attachment contents. To copy a file, a reachable eligible device must still hold its bytes. For recovery after losing a computer, create a manual encrypted backup and keep the recovery key separately. Local-file backups work without cloud storage; configured builds also offer Google Drive. Read [Link devices](link-devices.md) and [Back up and restore](backup.md).

## What can a team do inside a conversation?

- **Find a decision from an earlier discussion.** Search locally available messages and jump to the original conversation. Collect related messages in Favorites with your own searchable notes. See [Search history](history.md) and [Favorites](favorites.md).
- **Share what is on screen.** Capture a region, annotate it and review the result before sending. For sensitive conversations, compare safety numbers through a trusted channel and choose how protected content appears in previews. See [Screenshots](screenshots.md), [Contact verification](verify-contact.md) and [Privacy controls](privacy.md).
- **Talk live on the LAN.** Experimental calling supports direct voice and video calls and group voice meetings. Participants need live media paths and calling enabled; a post office cannot carry meeting audio. See [Experimental calls](calls.md).
- **Customize an offline installation.** Import a local ZIP for themes, avatars or stickers. Installed packs work offline. If someone lacks a sticker pack, they see its text fallback. See [Customization packs](customization-packs.md).

## Does Mesh-Talk include an LLM?

Mesh-Talk does not embed a language model or send account data to an AI service for its help system. External assistants can read public documentation. The optional read-only documentation MCP serves only public help from a configured local checkout; it does not provide access to private conversations.

A script or bot can send text or replies through a dedicated headless participant. A local assistant can also send through the signed-in desktop account when the user enables access for selected conversations. See [Bot and script integration](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/bot-integrations.md). Public documentation access does not authorize sending messages. Read [Local agent access](local-agent-access.md) and [Documentation MCP setup](https://github.com/OctopusGarage/mesh-talk/blob/main/tools/help/README.md).

## Which version do these instructions describe?

The online reader displays its documentation source version. Source documentation is not proof that a matching Stable release has been published. Check your installed version and release notes before following instructions. A clean website build publishes the current version snapshot; older installed apps retain their bundled manual.

[Install and update](updates.md)

## Further reference

[Source repository and project overview](https://github.com/OctopusGarage/mesh-talk)

[Architecture and security boundaries](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/ARCHITECTURE.md)

[Network topology contracts](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network-design-reference.md)
