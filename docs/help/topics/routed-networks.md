# Connect across networks

## How do I chat over Tailscale or EasyTier?

First confirm that the two computers can reach each other through the existing network. Mesh-Talk does not create a VPN. A coworker can be missing from the LAN list even when a direct connection works because local multicast discovery may stop at a subnet boundary. Try the routed discovery steps below, then send a test message and ask your coworker to reply.

## Can two offices chat when their users are online at different times?

Yes, if the sites have a reachable path and an eligible post office accepts the
encrypted message while the sender is online. For example, an existing
Tailscale route can connect the offices. The recipient can pick up the message
later if the office is reachable and still holds it. An existing route alone
does not store a message for an offline colleague. Check [post-office send and
receive settings](post-offices.md) and [recipient confirmation](delivery.md).

## Use an existing reachable path

1. Set up the routed network outside Mesh-Talk, such as Tailscale or EasyTier.
2. Open **More → Settings → Discovery & connections**.
3. Choose **Device discovery scope → Local and routed networks**. For mutual discovery, turn on **Automatically discover devices** and **Announce this device** on both computers. Mesh-Talk can use supported local Tailscale and EasyTier inventories when available.
4. If discovery is unavailable, choose **Add device address…** and supply the reachable remote endpoint. An IP address or hostname uses the default discovery port. For a custom discovery port, append it as `host:port`, or use `[IPv6]:port` for an IPv6 address. A sent query still needs a valid reply before the device appears.
5. Check **More → Connection** to distinguish discovery from an established connection.

Mesh-Talk does not install a VPN, join IP subnets, or make an unreachable address reachable. **Local network only** limits public discovery sources; it is not a connection firewall and does not revoke an already authorized contact.

## Understand the route details

In **More → Connection → Peers**, expand **Route details** under a post office.
Compare the directory target with the address that last replied. A gateway can
answer on behalf of another office without forwarding all its ports. A reported
office without a verified host is shown for troubleshooting only. You can still
exchange messages through connected, trusted post offices without seeing each
one as a connection choice.

The estimated cost helps order relay candidates. A lower value generally
indicates a faster or more reliable route. A retry delay applies to the indicated
operation. Discovery hops describe how a device was introduced. Check the
message's delivery status to see whether the recipient confirmed it.

## Use a post-office bridge

A configured, trusted post-office bridge can introduce opted-in participants across sites. **Use post offices**, relay send/receive permissions, and **Discover peers through a post office** are separate choices. Invisible mode suppresses public disclosure.

Trusted relays need an existing reachable path between sites; enabling discovery does not create one. Encrypted messages and eligible file transfers can use configured relay paths, while calls and full linked-device synchronization need their own live paths. See [Use post offices](post-offices.md) for participation and delivery limits.

## Further reference

[Routed discovery guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/routed-network-discovery.md)

[Relay operator federation setup](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md)

[Network topology and communication boundaries](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network-design-reference.md)
