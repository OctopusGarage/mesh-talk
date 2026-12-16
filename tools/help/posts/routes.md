---
date: 2026-12-16
category: Guides
kind: Guide
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: crates/mesh-talk-core/src/discovery/service.rs, scripts/e2e-network-handoff.py, docs/routed-network-discovery.md, docs/help/topics/routed-networks.md, docs/help/topics/find-people.md, docs/help/topics/diagnostics.md, docs/help/topics/verify-contact.md
---

# The laptop is reachable. Why is the contact missing?

At the office, two laptops discover each other in seconds. Take one home and the name disappears. Enter its address manually and the conversation starts working again. What changed?

A route between two addresses and a way to learn those addresses are separate conveniences. On a small LAN they usually arrive together. Crossing a subnet boundary is a surprisingly effective way to pull them apart.

## What the office network did for you

Start with two compatible desktops, both signed in. Check **Device discovery scope** and **Invisible mode** on both. When public LAN discovery is enabled, a desktop announces itself at startup. Use matching active UDP discovery ports, normally `47474`. On first sight of a new LAN peer, a desktop can reply to the source IP at the configured discovery port. A routed query instead gets its reply at the source socket.

Why bother replying when both parties periodically announce themselves? Picture a network where Alice’s multicast reaches Bob, but multicast in the opposite direction gets lost. Bob knows about Alice. Alice still has an empty list. A direct reply can close that gap, provided unicast traffic can get back to her.

Replying to every routine announcement would create a lot of unnecessary traffic. The roster distinguishes a newly seen device from a refresh. The [discovery implementation](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/crates/mesh-talk-core/src/discovery/service.rs) also schedules a startup burst at offsets of 100, 500 and 2,000 milliseconds. These are opportunities to survive packet loss. They give no deadline by which a contact must appear.

## A route can carry the reply without carrying the introduction

At home, Alice may have permission to reach Bob’s office address over an existing private route. The devices can exchange individually addressed traffic while local multicast announcements stay inside each LAN. Neither desktop has heard the other introduce itself on this new path.

In **Discovery & connections**, choose **Local and routed networks**. A supported local inventory can supply candidate host addresses. An unseen change can take up to five minutes to reach collection. Try **Connection → Rescan** before writing off a missing host. Mesh-Talk interleaves and deduplicates candidates and limits a snapshot to 256 UDP endpoints. One host can account for more than one endpoint because desktop and managed relay discovery can use different ports.

That limit makes discovery work finite. It also explains why a large inventory should never be treated as a complete list of reachable Mesh-Talk users. An address is a place to ask a question. An authenticated answer tells you considerably more.

## Follow one address through three checks

Suppose your network administrator gives you `192.0.2.24`. This is a documentation address. Substitute the actual authorized address in your environment.

**First, check the discovery endpoint.** Choose **Add device address**. A bare host uses the default discovery port. If the remote desktop uses a custom discovery port, enter the host and that port together. A saved change takes effect on the remote desktop’s next runtime start. Check the active endpoint in diagnostics before assuming the new setting is live.

**Then, check the advertised connection.** A signed response advertises where the desktop accepts TCP connections. The desktop chooses that port and attempts to reuse it. A network rule that passes UDP discovery alone can therefore produce a convincing contact list and a conversation that never connects.

**Finally, check the person and the exchange.** Verify the full safety numbers over a trusted channel. Send a fresh, harmless message and ask for a reply. A familiar address may have been assigned to another machine. The application still needs to authenticate the peer.

| Last successful step | Next observation to collect |
| --- | --- |
| The address appears in an inventory | Does a fresh discovery query get a reply? |
| A signed announcement arrives | Does the advertised TCP endpoint connect? |
| A connection opens | Does the contact’s verified identity still match? |
| A message is confirmed | Can the recipient open the attachment? |

A common port mix-up is trying to use the advertised TCP listener in the manual discovery field. Consider an illustrative desktop whose announcement advertises TCP `53120` while its discovery socket uses UDP `47474`. The address entry for discovery would be `192.0.2.24:47474`. After the signed answer, the app can learn about `53120`. Copying the latter into the discovery field would send the initial query to the wrong place.

## The more frustrating case is when it worked yesterday

Now let Bob leave the office with his app running. His laptop changes interfaces. The old connection can fail while queued messages still refer to the same person. Throwing away the message would be wrong. Continuing to send to the stale endpoint would be equally unhelpful.

Mesh-Talk separates the outgoing event from the route used for a particular attempt. A changed endpoint can cancel an obsolete delivery attempt and allow another try with the retained event. On the same IP, a newer signed listening port can supersede a cached one. An unrelated device refreshing its announcement should leave Bob’s transfer alone.

This also explains why repeatedly sending the same sentence by hand is a poor diagnostic. You are creating new messages while the earlier one may already be waiting for a usable path.

## How we exercise a handoff

The [network handoff fixture](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/scripts/e2e-network-handoff.py) moves running processes between two Linux bridge networks. It leaves the apps running and avoids a manual rescan. It checks both queued and fresh messages, looks for duplicate history and waits for recipient confirmation. In a separate phase the two test contacts verify one another and enable relay use before custody. The post office moves, the recipient retrieves the payload while the sender is disconnected, and the sender checks confirmation after reconnecting.

The default budget is configurable. For the direct handoff, the 15-second clock for queued work starts **after the replacement route is attached**. Fresh messages have a separate check. Relay pickup and sender recovery also have separate windows. Time spent joining Wi-Fi or waiting for an administrator to restore a route falls outside the direct recovery window. A lab acceptance budget would make a poor promise to someone standing in an airport.

If you remember one diagnostic shortcut, try a known reachable address once and record which step changed. A successful manual introduction points toward discovery. For a freshly observed peer, check the advertised TCP endpoint, pinned identity and admission settings independently. For a confirmed file card, check transfer consent, available sources, connectivity and completion. A card can arrive before the document.
