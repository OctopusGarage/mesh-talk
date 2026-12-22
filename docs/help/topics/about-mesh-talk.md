# About Mesh-Talk

Mesh-Talk is an open-source, decentralized LAN messenger for macOS, Windows and Linux. Local accounts can use end-to-end encrypted group chat, direct messages and file sharing on a reachable LAN without internet access or a central messaging server. Connect across subnets or offices through existing routes or trusted post-office bridges over reachable paths. An optional peer-operated post office can hold encrypted messages for offline recipients.

## Do I need a LAN messenger or a file transfer tool?

For an occasional handoff, try sending one file between two computers. If you also need to discuss revisions, send the file in a group channel and reply to it there. Ask a teammate to reconnect later and check whether they can recover both the discussion and the attachment. These have [different availability requirements](send-files.md).

## Can our office keep group chat working when the internet goes down?

Yes. Coworkers using Windows, macOS or Linux can keep exchanging end-to-end encrypted messages and files in private group channels while their computers can still reach each other on the office LAN. Each coworker uses the desktop app and a local account. No central messaging server or cloud login is required.

Follow the [offline office setup and test guide](offline-office.md) to prepare the desktops, verify group messaging with the internet uplink disconnected, and diagnose blocked peer connections.

## Can I sync missed group messages from another member after the sender goes offline?

Yes. Suppose Alice sends a group message while Carol is offline. Bob, another group member, receives it. When Carol reconnects to the LAN, she can recover Alice's message from Bob even if Alice has quit Mesh-Talk. This direct exchange works without a post office.

Carol must be authorized to read the message. Bob's device must be reachable, have sharing enabled, and still hold the required message and keys. If no eligible copy is reachable, Carol must wait. A recovered file card does not guarantee that the file contents are still available. See [group history and sharing settings](channels.md).

## Do I need an account or an internet connection?

You create a local account on your computer. No email address, phone number or cloud identity provider is required. Linked devices can share an account; an account and a device are different identities.

Messaging works without internet access when the participating computers share a reachable local network. Guest Wi-Fi isolation, firewalls and separate network segments can prevent communication. Offline operation does not mean every disconnected recipient can immediately receive a message.

Read [Start using Mesh-Talk](first-run.md), [Find people on your network](find-people.md) and [Linked devices](link-devices.md).

## Can two offices chat over an existing network and leave messages for offline colleagues?

Yes, with an existing reachable IP route or a configured trusted post-office bridge over reachable paths. If multicast stops at the subnet boundary, use routed discovery with a supported local device inventory, or enter a reachable device address manually. Discovery depends on reachable paths and has no vendor-operated global directory. Follow [cross-site setup](routed-networks.md) to check discovery and the connection separately.

If colleagues work different shifts, an eligible post office can accept an encrypted message while the sender is online and hold it for later pickup. The recipient needs a reachable office that still holds the message. Seeing someone in the roster does not prove that a message was delivered. Read [Set up offline delivery](post-offices.md) and [Understand message delivery](delivery.md).

## Are servers or relays required?

Reachable devices can communicate directly. Optional peer-operated post offices can temporarily hold encrypted events while a recipient is offline. They are actual running nodes, even though no central vendor service is required.

Offline delivery depends on eligible post offices, connectivity, capacity and retained events. It is not guaranteed permanent storage. Relay custody is not recipient delivery or a read receipt. Calls and direct device synchronization have separate reachability requirements. Read [Post offices](post-offices.md).

## What does encryption protect?

Messages and standard file transfers use end-to-end encryption by default. If you explicitly choose an unencrypted transfer, network observers and relays may see file contents and names. Direct messages use a Double Ratchet and channels use per-sender keys. Post offices cannot read message plaintext, but may observe routing metadata. Encryption does not hide all connection information or prevent a recipient from retaining content.

Compare contact safety numbers through a separate trusted channel. You can also enable account two-factor authentication with an authenticator app, lock the local screen, and control network visibility. Read [Verify a contact](verify-contact.md), [Privacy controls](privacy.md) and [File availability](send-files.md).

## Is Mesh-Talk anonymous?

No. Direct peers and relays can see connecting network addresses. A relay can observe traffic timing and volume. Review [discovery visibility](privacy.md) before joining a shared LAN.

## Which platforms and features are supported?

The desktop app supports macOS, Windows and Linux. It provides direct messages, channels, file sharing, linked devices and optional offline custody. Its protocol core is Rust; the desktop app uses Tauri and React. Check published release assets for available packages and platform requirements.

[Download and release notes](https://github.com/OctopusGarage/mesh-talk/releases)

## Can a file transfer resume after the sender disconnects?

An approved attachment transfer can resume when the missing bytes are available again. For a group attachment, another reachable member with sharing enabled, the required keys and retained contents can supply those bytes. With a configured post office, the sender can leave after the office has accepted the needed contents. A visible file card alone is insufficient. On a network the system reports as metered, restricted or of unknown cost, the desktop pauses automatic sharing of other members’ attachment contents. Messages and original file sends continue. See [Group file sharing](channels.md) and [Send and receive files](send-files.md).

## Can I keep chat history on two computers without a cloud account?

Yes. Link the computers to the same account and choose whether to synchronize history, file cards and attachment contents. To copy a file, a reachable eligible device must still hold its bytes. Unsent text drafts also synchronize between certified devices when history sync is enabled. Attached files and reply targets are excluded from drafts. See [Conversation drafts](history.md#keep-an-unfinished-message). For recovery after losing a computer, create a manual encrypted backup and keep the recovery key separately. Local-file backups work without cloud storage; configured builds also offer Google Drive. Read [Link devices](link-devices.md) and [Back up and restore](backup.md).

## What can a team do inside a conversation?

- **Welcome a new group member.** The owner can publish a group photo and announcement and choose how much retained text history to include in future invitations. New members receive eligible history after accepting; the invitation does not include attachment contents. See [Group settings](channels.md).
- **Send a folder or read a QR code in a picture.** Attach a folder to a conversation, or open an ordinary received image and choose to recognize its QR code. Review the decoded result before opening a link. See [Files and images](send-files.md).
- **Find a decision from an earlier discussion.** Search locally available messages and jump to the original conversation. Collect a discussion in Favorites with a searchable title, description and per-message notes. See [Search history](history.md#search-available-history) and [Save a discussion in Favorites](favorites.md#save-one-message-or-a-discussion).
- **Share what is on screen.** Capture a region, annotate it and review the result before sending. On macOS you can also use Apple Vision to extract and copy text from an ordinary chat image. Protected images exclude text extraction. See [Screenshots](screenshots.md) and [Copy text from an image](send-files.md).
- **Leave a voice note for a colleague.** Record up to 30 seconds, listen back and send the recording as an encrypted attachment. Once downloaded, the recipient can play it offline in a compatible player. See [Send a voice message](send-files.md).
- **Keep sensitive text and images out of previews.** Choose Verify to view to require authentication each time the recipient reveals the content. It hides again after 30 seconds and can be revealed again. Screenshots are still possible. See [Concealed messages](privacy.md).
- **Talk live across reachable sites.** Direct voice and video calls and group voice meetings need a live media path. Post offices can deliver meeting invitations, and site TURN services can relay audio. See [Calls](calls.md).
- **Draw or present during a call.** In a connected one-to-one voice or video call, invite your colleague to a shared whiteboard and export the sketch as a PNG. In a supported one-to-one video call you can also share one application window. See [Calls and whiteboard](calls.md#sketch-together-on-a-whiteboard).
- **Keep notes for yourself or forward a discussion.** Message Yourself saves text and files locally, even with no peers online. Forward eligible messages individually or as a merged, read-only record to a DM or group. Protected messages are excluded. See [Personal files](send-files.md) and [Message forwarding](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/message-forwarding.md).
- **Show one message to someone without the app.** Preview one ordinary text message and share a temporary browser link on a trusted physical LAN. Anyone who has the link and can reach it can read the text over plaintext HTTP. The link lasts up to 15 minutes and closes on app lock. See [Temporary LAN review](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/lan-review.md).

## Can developers exchange code snippets on an offline LAN?

Open **Code block** in the composer, optionally choose a language and paste a multiline snippet. The recipient sees the original indentation and can copy the code from an ordinary message. The snippet travels as encrypted text and is displayed literally. See [Sending code](delivery.md).

## How can I control who contacts me and which messages interrupt me?

- **Limit unsolicited contact.** Enable **Approved contacts only** for private messages, calls and file invitations on this device. Blocking an account overrides an existing approval. Joined groups keep their separate admission rules. See [Personal communication controls](privacy.md).
- **Mute a busy group.** Ordinary messages stay unread and searchable without desktop or badge alerts. A mention matching your display name can still notify you, subject to global notification, focus and privacy settings. See [Group notifications](notifications.md#mute-a-group).
- **Send a disappearing message.** Set its expiry before sending. The deadline runs from sending even if the recipient reads it later. Updated clients remove expired content from history; exported files and copies may survive. See [Message expiry](delivery.md).

## Can a team create its own themes, chat wallpapers and sticker marketplace?

Yes. Start with light, dark or OLED, or install a theme with custom colors and wallpapers. The app remembers the selected wallpaper for each theme. You can also choose a personal or group avatar and customize the desktop app icon on this device. See [Appearance](appearance.md).

Use [Pack Studio](https://octopusgarage.github.io/marketplace/studio/) to build and validate a theme, avatar or sticker ZIP locally in the browser. Share the ZIP directly for offline installation, browse the [official marketplace](https://octopusgarage.github.io/marketplace/), or subscribe to a third-party public HTTPS catalog. Refreshing a catalog does not install its packs. Installed packs work offline. New stickers travel as encrypted images and can be viewed once received, without installing the whole pack. Older ID-only stickers need the matching pack to display their artwork. See [Customization packs](customization-packs.md).

## Does Mesh-Talk include an LLM?

Mesh-Talk does not embed a language model or send account data to an AI service for its help system. External assistants can read public documentation. The optional read-only documentation MCP serves only public help from a configured local checkout; it does not provide access to private conversations.

## Can an AI assistant post to a group using MCP or a local API?

Yes. Choose the interface according to the task:

- **Ask about the app.** The [documentation MCP](https://github.com/OctopusGarage/mesh-talk/blob/main/tools/help/README.md) searches and reads public help articles. It works without a signed-in desktop account.
- **Post build alerts or scripted replies.** Run a dedicated headless bot and give the client a grant for specific conversations. The separate [messaging MCP server and CLI](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/bot-integrations.md) can send text or replies and check acceptance using a retry key. Send acceptance alone does not confirm recipient delivery.
- **Send through your desktop account.** Enable [local agent access](local-agent-access.md) for selected contacts or joined groups. The loopback HTTP API works while Mesh-Talk is running and unlocked. Choose one hour or ongoing access and revoke it in Settings.

The AI runs in the external assistant. Sending permission provides no chat history, and incoming messages do not automatically trigger an AI reply.

## Which version do these instructions describe?

The online reader displays its documentation source version. For Stable installation and feature availability, start with the [latest Stable release](https://github.com/OctopusGarage/mesh-talk/releases/latest), then read the user guide at that release tag or open the manual bundled with your installed app. The online guide can cover changes that are still in development or available only in a prerelease.

[Install and update](updates.md)

## Further reference

[Source repository and project overview](https://github.com/OctopusGarage/mesh-talk)

[Architecture and security boundaries](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/ARCHITECTURE.md)

[Network topology contracts](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network-design-reference.md)
