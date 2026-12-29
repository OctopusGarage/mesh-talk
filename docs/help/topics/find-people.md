# Find people on your network

Check discovery, visibility and connectivity when someone is missing from the sidebar.

## Start with the local network

1. Confirm both people are signed in and running Mesh-Talk.
2. Confirm the computers share a reachable network. Guest Wi-Fi, client isolation and separate VLANs can prevent peer communication.
3. Open **More → Settings → Discovery & connections**. Enable **Automatically discover devices** on your computer. Ask the other person to enable **Announce this device** and check that **Invisible mode** is off on their computer. Check **Device discovery scope** on both computers.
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

Use the left rail to switch between Chat, Forum, Moments, Drive and Favorites.
You can return to your reading position during the same session. On wide
windows, choose **Show alongside chat** and drag the divider or use its arrow keys.

Open **Forum** in the rail. Select a post to read it beside the list on wide
screens. Search matches titles, excerpts and authors on this page. Press Enter
to search from the first page, then use Next to continue. Select an author
in a post to filter by account. Choose **Latest updates** to sort across pages. **Save draft** keeps one
draft on this device across restarts. Resume it to update the saved version.
Unread tracks the last opened version on this device.

Expand the network settings to enable **Smart offline** for this visit.
It can cache up to two posts with images. Use **Save post** to keep a copy
independently of the browsing cache.

To keep serving posts when your publishing device goes offline, enable history
sync on an authorized second device, wait for the posts to appear there, then
enable hosting and choose a sharing scope on that device. Keep it running and
unlocked. Disable hosting there to stop serving posts signed on other devices.
Turning off history sync alone only stops new copies from arriving.

This experimental forum starts with sharing off on each device. Write offline, use Markdown and add
images by pasting, dropping or choosing a file. Preview the post before
publishing. Set the sharing scope separately on each device. The LAN scope
follows the current physical network. **All permitted reachable networks**
also admits eligible authenticated routed peers. Pausing sharing keeps your
originals. Authorized devices of your account can edit synchronized posts.
If two devices edited independently, review the competing versions and save
a merged version.

Open a post to download the verified text and embedded images. **Save post**
keeps a private offline copy under **Saved posts**. A pending save still
needs a reachable source. Updates replace the complete
saved version when available. If the author withdraws it, a completed saved
copy remains marked as withdrawn. **Clear browsing cache** removes ordinary
copies and preserves favorites. Remove a saved post separately to release it.

To let others carry a post to another network, enable redistribution on that
post. A reader must save it, explicitly enable sharing of the saved copy
and choose a sharing scope on their device. Readers cannot edit your signed
post. They can pass on a verified update after receiving it. Open **Saved posts**
to stop sharing a copy while keeping the post and private note. Removing the
save also stops forwarding. Clearing the browsing cache keeps saved copies
and their sharing choices. Turning sharing
off cannot recall copies already distributed. Older clients can still read
directly from the author.

## Further reference

[Network troubleshooting](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/operations/troubleshooting-guide.md)
