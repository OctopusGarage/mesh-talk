# Find people on your network

Check discovery, visibility and connectivity when someone is missing from the sidebar.

## Start with the local network

1. Confirm both people are signed in and running Mesh-Talk.
2. Confirm the computers share a reachable network. Guest Wi-Fi, client isolation and separate VLANs can prevent peer communication.
3. Open **More → Settings → Discovery & connections**. Check **Device discovery scope** and whether **Invisible mode** is enabled.
4. Open **More → Connection** for the connection diagnostics. Inspect local interfaces and known peers, and rescan if needed.
5. If needed, open **Add device address…** in Discovery & connections and enter the other device's reachable address.

Local discovery uses signed UDP multicast on port 47474 by default. To change
it, open **Settings → Discovery & connections → Local UDP discovery port**, save, and
restart Mesh Talk. Use the same port on devices that should discover each other
on the LAN. If Mesh Talk cannot bind the chosen port, it tries 47474 and shows
the active port in diagnostics.

For messaging, Mesh Talk uses an authenticated TCP connection on the app's advertised listening port. Firewalls must allow the relevant traffic. The diagnostics troubleshooting page gives platform-specific guidance; do not guess a fixed TCP port.

## See how a member was discovered

Open a member's profile and look at **Discovered via**. **Local LAN · UDP multicast**
means this client observed local discovery. **Post office · name** identifies an
introducing post office; its endpoint is shown underneath. Multiple sources can
appear together, and each disappears when its observation expires. If an office's
name cannot be resolved uniquely, the profile shows its endpoint without guessing
the name. This identifies discovery, not a person's location or the route of each
message.

## Discovery is not a delivery guarantee

A known or recently observed device is not proof of a working message path. An offline contact can remain in your list. Invisible mode and reply permissions can affect public discovery and admission independently of IP reachability.

For different networks, read [Connect across networks](routed-networks.md). For a known person whose messages are pending, read [Understand delivery](delivery.md).

## Read nearby posts

Choose **Nearby Posts** in the sidebar to browse posts from compatible devices on your current LAN. Use the sharing control to make your own published posts available to nearby readers. Sharing follows your device when you change networks. You can write while offline and enable sharing later. Pausing sharing preserves your posts.

Open a post to cache its text for offline reading. Refresh to check for edits or withdrawals. If you only saw the preview, the author must be reachable to download the full text. Your device never offers another person's cached post. Edit or withdraw your own posts on the device that published them.

## Further reference

[Network troubleshooting](https://github.com/OctopusGarage/mesh-talk/blob/main/specifications/troubleshooting_guide.md)
