---
date: 2026-12-16
category: Guides
kind: Guide
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/offline-office.md, docs/help/topics/find-people.md, docs/help/topics/verify-contact.md, docs/help/topics/send-files.md, docs/help/topics/diagnostics.md, docs/help/topics/channels.md, docs/help/topics/first-run.md
---

# How to rehearse an internet outage without fooling yourself

A room full of people can keep chatting after someone pulls the uplink and still be unprepared for an outage. Try closing both apps and starting again.

The first exchange might have reused a connection established while everything worked. An emergency plan has to cover the person who arrives twenty minutes late, opens a laptop and needs to find the rest of the team.

This exercise separates those situations. It uses two computers, an isolated test network and one small document. A third computer lets you test first contact while the uplink is down.

## Write the pass condition before touching the router

Imagine a print shop. At the start of a shift, the operator needs the current production sheet. The designer needs to know which revision the operator opened. Seeing a colleague in the contact list would be a poor rehearsal for that job.

Give the operator just one instruction. Open each new attachment from the chat and reply with its complete revision line. The designer should privately generate a random code for Run 14 and put it beside the revision number in a small document. Keep it on the sending computer, outside any shared folder. Create Run 15 only after the cut, with a new secret code and the same filename. An old copy should look convincing until someone opens it.

Use a spare router or a network approved for testing. Leave production equipment alone. Install Mesh-Talk on each computer beforehand and create separate local accounts. An installer you can only download after the internet fails is already a problem worth finding.

## Round one · Establish a baseline

Connect both computers only to the test LAN. Disconnect hotspots, secondary adapters and VPNs on every participant before starting. Verify that the router has internet access. Open a direct conversation, select **Verify contact** and compare the displayed identities in person, checking each device against its owner’s full safety number. Mark verified only after a match. Create a regular private group and have the operator accept the invitation.

In the direct conversation send Run 14 with encrypted transfer enabled. On the sent card expand **Recipient devices**. Record **Received** for the intended device separately from the operator’s reply. Require both a complete transfer and the correct revision line before proceeding. Record each machine and its connection type.

If this first round fails, leave the uplink alone. Repeat the baseline with a new code to see whether the failure persists. Open **More → Connection** on both devices and check for a usable local interface and listening endpoint.

## Round two · Change exactly one thing

Disconnect the test router’s internet uplink. Leave the router powered and keep the computers on their original Wi-Fi or Ethernet connections. Check the router’s WAN status and verify that a fresh external request fails on each computer while the local router remains reachable. If another path remains available or isolation is uncertain, mark this round inconclusive.

Send a fresh line of text. Create and send Run 15 as described above. Check **Received** again on the intended device. Ask the operator to open the new attachment and reply with its contents. Write down the first point where the observed result departs from the expected one.

- **The chat still works, but no file opens.** Look for a pending transfer decision at the recipient. Check whether the source still has the file. A message confirming the offer can arrive before the file does.
- **The reply matches Run 14.** Check which file the designer sent and which attachment the operator opened. Either person could have picked the earlier revision.
- **The reply matches the private Run 15 line.** With the device receipt, this is evidence for both transfer and retrieval of the new revision. Keep the uplink disconnected.

## Round three · Make discovery earn its place

Quit the app on both computers, reopen it and unlock the same accounts. Do not create replacement identities. Send a new challenge, such as the last four characters of a freshly chosen order number.

A successful restart shows that these installations could resume communication. They may still have remembered routes. Bring a third computer onto this LAN for the first time, with a fresh local account and no other connection. Check **Discovered via** in the profile. Record a fresh **Local LAN · UDP multicast** observation separately. An introducing post office can also appear here. Neither observation identifies the path of a particular message.

Verify the newcomer in person as before. Have the owner invite the new account to the group and wait for acceptance. Send a fresh challenge inside that group and require the newcomer to reply there. A private reply would leave group membership untested.

If only the newcomer fails, inspect the fresh peer observations in **Connection → Peers**. Use **Announce now** and check both sides. A known pair succeeding while a new device stays invisible is a good reason to investigate discovery traffic before changing any account settings.

## A useful failure to arrange on purpose

If the test router offers an isolated guest network, move just the third computer onto it. Some guest networks permit internet access while preventing clients from talking to one another. Your router’s exact behavior is part of what you are testing.

Use different challenges on the guest network and after returning to the original LAN. Record when each reply arrives. A delayed answer to the first challenge cannot pass the second. A failure confined to the guest network gives the next shift a useful question. Which network did the new arrival join?

| Observation | What it establishes | Still untested |
| --- | --- | --- |
| Run 14 received and private code returned | Baseline transfer and retrieval worked | Loss of internet |
| Run 15 received and private code returned under isolation | New revision transferred and code retrieved | Restart and rediscovery |
| Both apps reopen and exchange a new challenge | Returning peers can communicate | First contact |
| Fresh LAN observation and new member’s group reply | LAN discovery observed and group exchange worked here | Another subnet |

## Leave the next shift a short record

A useful entry reads something like this. “Two wired computers exchanged Run 15 with the uplink disconnected. Both reopened successfully. A new Wi-Fi client could join on the staff network. We did not test the second building.” This is an example of a report, not a measurement of your site.

That last sentence matters. A working LAN in one building says very little about a second building whose route crosses the failed uplink. Repeat the exercise at each boundary the team actually relies on. Keep the [connection troubleshooting guide](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/diagnostics.md) available locally, along with the installers and a copy of the acceptance steps.
