---
date: 2026-12-16
category: Overview
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/about-mesh-talk.md, docs/help/topics/offline-office.md, docs/help/topics/find-people.md, docs/help/topics/verify-contact.md, docs/help/topics/routed-networks.md, docs/help/topics/post-offices.md, docs/help/topics/channels.md, docs/help/topics/delivery.md, crates/mesh-talk-core/tests/channel_peer_recovery.rs, docs/network/post-office-metadata-privacy.md
---

# What still works when the internet goes down?

A cinema loses its internet connection. Downstairs, the ticket desk can still reach the projection booth. A volunteer who arrives an hour later gets the news too. Those two successes depend on different things.

Imagine a film festival with two screenings about to start. The projector in Hall A fails a sound check, so the team moves the opening film to Hall B. Someone has to update the signs, the slide on the screen and the announcement going out to ticket holders. Then the internet connection drops.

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

## The first message has two journeys

Consider the very first time the desk and booth try to talk. The projectionist has given Jo a name, but a computer needs an address. It also needs some reason to believe that the other end of a connection belongs to the person Jo has in mind.

On an ordinary local network a desktop can introduce itself by sending a small signed announcement to a multicast address. Several nearby computers can listen at once. This saves Jo from collecting a list of addresses for every visiting filmmaker. It also explains why a network that works perfectly for browsing the web can be terrible for introductions. An access point may let every guest reach the internet while keeping guests apart.

The introduction tells a peer where to try a conversation. A second exchange uses the advertised TCP listener. These two jobs can fail independently. For example, a firewall might let a signed announcement through and block the subsequent connection. Jo sees the booth in her list, sends the correction and waits.

```sequence
Finding the booth and reaching it
Desk | Venue LAN | Booth
3 > 2 | Signed announcement
2 > 1 | Local discovery
1 > 3 | Connect to advertised port
3 > 1 | Authenticate the peer
1 > 3 | Encrypted conversation
```

The first two arrows depict one multicast announcement crossing the LAN. There is no directory process inside the switch. The later arrows compress a two-way handshake and exchange. They show why a name in the sidebar is such weak evidence for a working conversation.

A signature can establish continuity with a key. It cannot tell Jo that the person who chose the display name “Projection” is working at this festival. For first contact, Jo can compare the full verification information with the projectionist in person before sending private details. The short walk upstairs is a useful opportunity to establish something the network cannot.

This separation also gives the team a cheap diagnostic. If a fresh reply arrives after entering a reachable device address manually, investigate automatic discovery. If a fresh announcement arrives but the conversation still fails, check the advertised listener, contact identity and admission settings. Changing the multicast port will do little for a blocked conversation port.

## Draw the network a second time, with a clock

A floor plan omits the most interesting connection in the building. Jo can leave at five and Sam can arrive at six without ever being online together. The booth can join those two parts of the day.

Here is an invented shift schedule. Each band marks the interval during which a computer is awake and reachable on the staff network. Assume the people are authorized group members, history sharing and recovery are enabled, and the booth keeps the correction.

```window
Who can exchange the correction?
16:00 | 17:00 | 18:00 | 19:00
Jo | 0 | 60
Booth | 30 | 150
Sam | 120 | 180
```

The desk and booth have thirty minutes of overlap. The booth and Sam have another thirty. If Jo sends at 16:45 and the booth accepts the message, Sam can ask for it at 18:05. The building never had a moment when all three needed to be online.

Now change only Sam’s visit. Suppose Sam visits the booth from 16:30 to 16:40 and never returns. Jo still delivers the correction at 16:45. On paper there is still a line between every pair that needs one. Yet no information can travel from 16:45 back to 16:40. Sam needs another opportunity after the copy arrives.

That small change is why counting reachable peers can be misleading. Adding ten laptops that all disappear at five contributes less to this particular handoff than one modest computer that spans the gap. When choosing where to put a shared machine, look for the missing hour in the schedule.

## Why the booth can help the evening shift

Sam was already in the group when Jo sent the correction. His laptop was closed. By the time he opens it, Jo has gone home. The projectionist has the notice and is still connected.

If the projectionist’s device permits sharing and retains the message and required keys, Sam can recover that part of the conversation from it. Sam needs permission to read the history and must allow recovery from members. He can see Jo’s message under Jo’s name. The projectionist can supply a copy without becoming the author of the announcement.

This is a useful property of a group that works in shifts. Nobody had to predict that the booth would be the last computer awake. An ordinary participant who needed the schedule for their own work can also help another member catch up.

Now change just one fact. The running order went in a private conversation between Jo and Sam. The projectionist happens to have received the same words in a different conversation. Could the booth fill the gap in their private exchange?

Those are two separate messages with different audiences. Membership in the projection group gives the booth no authority to supply Jo and Sam’s private history. That distinction matters when deciding where to send information that a whole shift will need.

## How to tell whose copy came back

There is a trap in demonstrating this feature. Leave Jo’s computer running while Sam reconnects and a broken member-recovery path could look perfectly healthy. Sam might simply have caught up with Jo. Turn off Jo’s computer and the booth might still have the message queued in memory. We want to know what survives closing the applications.

A three-process integration test in the project isolates that question. It uses two short messages so that it can establish a shared starting point before creating a gap. The first message reaches the future absentee. The absentee stops. The author writes a second message and a remaining member receives it. At this point the test shuts down both of the surviving processes.

```sequence
A recovery experiment with a cold restart
Author | Holder | Reader
1 > 3 | Establish shared history
1 > 2 | New event, reader away
--- | All three processes stop
2 > 3 | Recover with author absent
--- | Inspect the reader’s disk
```

The useful detail is what the test compares. It opens the holder’s saved history and takes the identifier of the second event. After the holder and reader restart, the author stays down. The reader must see the message attributed to the author. Once the reader closes, its saved history must contain the same identifier and text.

Why compare identifiers? Imagine two announcements an hour apart that both say “Doors open.” Grouping by text would collapse two decisions into one. Assigning a fresh identity every time someone supplies a copy would make a single announcement look like several decisions. Carrying the original identity through recovery lets the reader distinguish those cases.

The test checks that the record exists. You would need a separate count to prove it appeared exactly once. It also uses text. A projectionist recovering a message that says “Use this slide” still has to retrieve the image. Those limits are part of what makes the experiment useful. It tells us precisely which piece of the festival plan it can support.

## When a permanent desk earns its keep

A small changeover with no overlap is awkward. Suppose every projectionist closes their laptop at five and the evening team arrives at six. Even with a healthy LAN, there may be no available copy for the new shift.

One option is to run a **post office** on a computer the team expects to leave on. An eligible office can accept an encrypted envelope for a recipient and hold it for later pickup. It need not join the projection group to do that work. It can observe information about the exchange, such as connection timing and traffic volume. Choose its operator with that visibility in mind.

The practical question becomes whether the sender reached the office before leaving and whether the recipient can reach it while the envelope is still there. Space and retention are limited. An office can also lose power. Its acknowledgement tells Jo that the office accepted a copy. Only confirmation from the recipient account establishes receipt there. For a room change, Jo may still want a reply from the person who will move the sign.

There is a modest but important choice here. The festival can start with two laptops. It can add an always-on peer when the timetable creates a reason to keep one running. The live conversation between the desk and the booth still has its own path if that peer goes away.

## Across town, distance is the wrong measurement

The office across town could be easier to reach than a guest laptop three metres away. A private network might already connect both buildings, while the venue’s guest Wi-Fi deliberately isolates every visitor.

Local announcements often stop at a network boundary. If a working route already exists, routed discovery or a manually supplied reachable address can help introduce two devices. A configured trusted post-office bridge is another option when the offices have a working path between them. Once the only link across town goes down, entering an address cannot carry a message over the break.

The same caution applies to names. A familiar profile in the sidebar may be a contact the device remembers. For a first exchange, compare contact verification details over a separate trusted channel. For a live check, ask the other side a new question. Those checks answer different concerns about identity and reachability.

## What the operator learns

Suppose the venue offers to host a post office in its equipment room. The technician asks a fair question. Will running it give me a readable list of the private groups using the cinema?

In the encrypted mailbox design, the endpoint wraps the original signed event before handing it to the office. The outer record has an opaque mailbox identifier. The original conversation, author information and links to earlier events travel inside the encrypted object. That lets the office keep a queue and recognize a retry without needing a readable programme of the team’s discussions.

A person watching the machine still has a clock. They can observe the immediate peer on a connection, the volume of traffic and repeated visits to a mailbox. A burst just before every screening may reveal the festival’s rhythm. The operator of a second trusted office may also recognize the same federated mailbox. Even a system that conceals the words leaves traces of the work.

For a public film schedule, continuity through a shift change may easily justify that trade. For a private conversation with a visiting filmmaker, the fact of regular contact might itself matter. Decide which exchanges need an intermediary and who is an acceptable operator before relying on one. The ability to host a service locally makes that decision visible to the people using it.

## A better plan for opening night

I would give the desk a one-page seating plan with three extra marks. Circle the computers that can talk while the uplink is disconnected. Put a star beside the machines that stay powered through a shift change. Draw a line wherever the team relies on an external route.

Then ask three people to act out the change to Hall B. Have the booth reply while the desk is online. Bring an existing group member back after the desk closes. Finally, have the office across town acknowledge the change through the route it actually depends on. Record each outcome separately. If the office has no route during the outage, decide in advance who will call it by another means.

For the first screening, the shortest useful exchange may be a single line from the booth. “Hall B is on the projector.” That sentence says something a green dot beside a name never could.
