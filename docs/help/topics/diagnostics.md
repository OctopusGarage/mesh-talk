# Troubleshoot a connection

Use the connection diagnostics to gather evidence before changing network settings.

## Open diagnostics

Choose **More → Connection**, or **Connection Diagnostics…** in the desktop tray menu. The diagnostics dialog separates overview, peers, logs and troubleshooting.

1. Check whether the app has usable network interfaces and a listening endpoint.
2. Review discovered peers and the freshness of their observations. Expand [Route details](routed-networks.md#understand-the-route-details) to compare post-office paths and directory responses.
3. In **Peers**, choose **Announce now** to announce this device and rescan the LAN. Check the peer list for a fresh observation.
4. Open troubleshooting for platform-specific firewall guidance or the manual connection flow.
5. If you need to report a problem, open **Logs**.

A known endpoint may be a gateway or relay. Presence, authorization and successful transport are different facts. Avoid treating a listed IP as the person's physical location or proof of delivery.

## Share only what is needed

In **Logs**, choose **Save support summary** to save a text file with the app
version, operating system, processor architecture, sample bytes, recognized records,
warning and error counts, and whether the sample contains a renderer failure or a sync-refresh listener failure.
It also reports unreadable archives skipped and drops recorded in complete recovery notices.
Zero recognized records means the sample cannot establish whether a failure occurred. The counts can include earlier
sign-in sessions on this installation.

**Show tail** displays recent log text. **Copy log tail** copies that text to the
clipboard. It can contain paths, network addresses and identifiers. Review the
excerpt before sharing it.

## Choose the next guide

Read [Find people](find-people.md) for missing peers, [Connect across networks](routed-networks.md) for routed paths, or [Understand delivery](delivery.md) for pending messages.

## Further reference

[Troubleshooting reference](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/operations/troubleshooting-guide.md)
