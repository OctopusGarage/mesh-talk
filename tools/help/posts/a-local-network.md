---
date: 2026-12-16
category: Overview
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/about-mesh-talk.md, docs/help/topics/offline-office.md, docs/help/topics/find-people.md, docs/help/topics/verify-contact.md, docs/help/topics/routed-networks.md, docs/help/topics/post-offices.md, docs/help/topics/channels.md, docs/help/topics/delivery.md
---

# What still works when the internet goes down?

At a small film festival, the internet connection fails just before the doors open. The projection booth needs a new running order. The ticket desk is downstairs. The person who wrote the schedule has already left. Which of those facts matters?

Start with a floor plan. The booth and the desk are on the same building network. The festival office across town normally connects through the internet. A volunteer arriving for the evening shift has a laptop in a backpack, asleep.

All three people might reasonably describe themselves as working offline. The person in the booth can have a live conversation with the desk. The office has lost its route into the building. The volunteer will need someone to keep a copy of the news.

That distinction explains most of the architecture of Mesh-Talk, an open-source desktop messenger for macOS, Windows and Linux. You can understand it by following one change to the programme through the building.

## Start with the smallest useful network

The first screening has moved to Hall B. Jo at the desk opens a private group with the projection team and sends the change. For this example the people involved have already joined the group, and their computers can communicate on the venue network.

Each person uses a local account. They can create one without reaching a cloud login service or supplying a phone number. Nearby desktops can discover one another through signed announcements on the LAN. When two devices can reach each other, they can establish an authenticated connection and exchange end-to-end encrypted messages. The venue can run this part of the evening without operating a messaging server.

Imagine drawing a red line through the internet uplink. The switch that connects the desk and the booth is still powered. A message can travel between them without crossing the red line.

```paths
Three ways the Hall B notice can travel
Live on the LAN | Ticket desk > Projection booth
Group recovery | Ticket desk > Booth copy > Late member
Optional custody | Ticket desk > Post office > Recipient
```

The first row requires the two endpoints to be reachable together. Read the other two rows from left to right over time. A computer in the middle can receive something while Jo is around and supply it after she leaves. The two middle computers have quite different privileges.

## Why the booth can help the evening shift

Sam was already in the group when Jo sent the correction. His laptop was closed. By the time he opens it, Jo has gone home. The projectionist has the notice and is still connected.

If the projectionist’s device permits sharing and retains the message and required keys, Sam can recover that part of the conversation from it. Sam needs permission to read the history and must allow recovery from members. He can see Jo’s message under Jo’s name. The projectionist can supply a copy without becoming the author of the announcement.

This is a useful property of a group that works in shifts. Nobody had to predict that the booth would be the last computer awake. An ordinary participant who needed the schedule for their own work can also help another member catch up.

Now change just one fact. The running order went in a private conversation between Jo and Sam. The projectionist happens to have received the same words in a different conversation. Could the booth fill the gap in their private exchange?

Those are two separate messages with different audiences. Membership in the projection group gives the booth no authority to supply Jo and Sam’s private history. That distinction matters when deciding where to send information that a whole shift will need.

## When a permanent desk earns its keep

A small changeover with no overlap is awkward. Suppose every projectionist closes their laptop at five and the evening team arrives at six. Even with a healthy LAN, there may be no available copy for the new shift.

One option is to run a **post office** on a computer the team expects to leave on. An eligible office can accept an encrypted envelope for a recipient and hold it for later pickup. It need not join the projection group to do that work. It can observe information about the exchange, such as connection timing and traffic volume. Choose its operator with that visibility in mind.

The practical question becomes whether the sender reached the office before leaving and whether the recipient can reach it while the envelope is still there. Space and retention are limited. An office can also lose power. Its acknowledgement tells Jo that the office accepted a copy. Only confirmation from the recipient account establishes receipt there. For a room change, Jo may still want a reply from the person who will move the sign.

There is a modest but important choice here. The festival can start with two laptops. It can add an always-on peer when the timetable creates a reason to keep one running. The live conversation between the desk and the booth still has its own path if that peer goes away.

## Across town, distance is the wrong measurement

The office across town could be easier to reach than a guest laptop three metres away. A private network might already connect both buildings, while the venue’s guest Wi-Fi deliberately isolates every visitor.

Local announcements often stop at a network boundary. If a working route already exists, routed discovery or a manually supplied reachable address can help introduce two devices. A configured trusted post-office bridge is another option when the offices have a working path between them. Once the only link across town goes down, entering an address cannot carry a message over the break.

The same caution applies to names. A familiar profile in the sidebar may be a contact the device remembers. For a first exchange, compare contact verification details over a separate trusted channel. For a live check, ask the other side a new question. Those checks answer different concerns about identity and reachability.

## A better plan for opening night

I would give the desk a one-page seating plan with three extra marks. Circle the computers that can talk while the uplink is disconnected. Put a star beside the machines that stay powered through a shift change. Draw a line wherever the team relies on an external route.

Then ask three people to act out the change to Hall B. Have the booth reply while the desk is online. Bring an existing group member back after the desk closes. Finally, have the office across town acknowledge the change through the route it actually depends on. Record each outcome separately. If the office has no route during the outage, decide in advance who will call it by another means.

For the first screening, the shortest useful exchange may be a single line from the booth. “Hall B is on the projector.” That sentence says something a green dot beside a name never could.

[Offline office guide at publication](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/offline-office.md) · [Post-office setup and limits](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/post-offices.md)
