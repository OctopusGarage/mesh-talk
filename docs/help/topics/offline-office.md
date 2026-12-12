# Keep office group chat working without internet

Mesh-Talk is an open-source desktop messenger for Windows, macOS and Linux. Coworkers can use end-to-end encrypted private group channels and share files during an internet outage while their computers can still reach each other on the office LAN. Each coworker uses the desktop app and a local account. No central messaging server or cloud login is required.

## Prepare before an outage

1. Get the [latest Stable desktop package](https://github.com/OctopusGarage/mesh-talk/releases/latest) for each operating system and CPU. Start each installation and [create a local account](first-run.md).
2. Put the computers on office Ethernet or Wi-Fi that permits peer connections. [Find coworkers on the network](find-people.md) and [compare safety numbers](verify-contact.md) over a trusted channel.
3. [Create a group channel](channels.md) and invite the participating coworkers. Have each coworker accept the invitation before testing.

## Test with the internet uplink disconnected

1. In a test window, disconnect the internet uplink while keeping the office LAN running. Keep the participating computers connected to the LAN.
2. Send a group message and a small file. Check for [recipient confirmation](delivery.md#read-the-message-state), and have a coworker open the received file. A visible file card can appear before the file bytes arrive.
3. If peers disappear, check whether guest Wi-Fi isolates clients or a firewall blocks local discovery or direct connections. Use [connection diagnostics](diagnostics.md) to check peer discovery, and [delivery details](delivery.md#inspect-delivery-details) to investigate pending messages.

## When a coworker or another office is unreachable

- **Coworker temporarily offline.** A reachable, authorized group member can share retained messages after the coworker reconnects if sharing is enabled and the member still has the required messages and keys. An optional peer-operated post office can temporarily hold encrypted messages for eligible offline recipients within its storage and retention limits. See [group recovery](channels.md#share-retained-history) and [offline delivery](post-offices.md).
- **Another office on a separate subnet.** Messaging requires an existing reachable route or a configured trusted post-office bridge over reachable paths. If the outage cuts those paths, coworkers on each reachable LAN can continue chatting locally. See [connect across networks](routed-networks.md).
