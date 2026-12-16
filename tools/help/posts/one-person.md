---
date: 2026-12-16
category: Overview
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/link-devices.md, docs/help/topics/calls.md, docs/help/topics/channels.md, docs/help/topics/delivery.md, docs/help/topics/about-mesh-talk.md, docs/help/topics/verify-contact.md, docs/multi-device-sync-design.md
---

# One person, two computers and a conversation that follows them

Halfway through a film festival, the programme editor leaves her desktop running and takes a laptop into the auditorium. Her colleague has one question about the next screening. Which computer should he call?

It would be strange to ask him to keep track of the editor’s movements. It would be stranger still if both computers opened their microphones when she clicked Answer on one of them.

This little scene captures a tension in a messenger that runs on its users’ own computers. We address a person. A particular machine must eventually do the work. Sometimes we want several machines to do it, and sometimes that would be a terrible idea.

Follow three exchanges with the same editor, Mira. Each puts a different meaning on the phrase “send it to Mira.”

## First, decide whose computer this is

Mira created her local Mesh-Talk account on the desktop. Her laptop is hers as well. She wants colleagues to recognize her usual identity when she replies from the auditorium. On the desktop she chooses to keep its account and displays a short-lived linking code. On the laptop she selects that computer, checks the account details and enters the code.

The direction matters. The computer showing the code keeps its account. The one entering it adopts that account, including its login name and password. If the second computer already has a different account, this operation does not merge two independent lives. Check which identity will survive before confirming a switch.

Now imagine the laptop belongs to a volunteer who takes over the auditorium each evening. Mira and the volunteer need the same screening schedule. Do they need the same login? Sharing an account would let the volunteer act as Mira. Separate accounts in a private group give them a shared place for the schedule while preserving who spoke.

That is the first decision I would make when setting up a team. Use account linking for one person moving among computers they trust. Use a group when several people need to work together.

## A message can arrive while a laptop sleeps

The colleague sends Mira a direct message. “Can we move the Q&A to Hall B?” Her desktop is reachable. Her laptop is asleep in its bag.

A recipient confirmation from an eligible device can establish that Mira’s account received the message. Her colleague can see a check while she is still walking down the stairs. The check says nothing about what is on the sleeping laptop’s screen or whether she has read the question.

When Mira opens the laptop, selected history can catch up from a reachable authorized source. That is a second exchange with its own prerequisites. The delay between the two exchanges can be as short as a walk to the next room or as long as the time it takes the two computers to find a working path again.

```paths
Three exchanges involving the same account
Direct message | Colleague > Mira’s desktop
History sync | Mira’s desktop > Mira’s laptop
Live call | Colleague > Both ring > Laptop answers
```

The rows show one possible evening. For the middle row, assume Mira has enabled history sync and both computers can reach each other. The call happens later, while both are awake and available. The caller addresses the same person each time.

## What would you take into the auditorium?

The obvious answer is everything, until you remember the desktop holds a week of footage and the laptop has very little free space.

Mesh-Talk offers separate synchronization choices for history, attachment contents, account profile, appearance and contact preferences. The full option enables all five. A person can choose to bring conversations along while leaving attachment contents out of that sync. Login credentials follow the kept account independently of those choices.

Consider what Mira expects to find when she opens the laptop.

| What she wants | What makes it possible |
| --- | --- |
| The question about Hall B | Available conversation history, authorization and a reachable source |
| The same public nickname and photo | Account profile synchronization |
| Her private name for a contact | Synchronization of her contact preferences |
| The actual film clip in a message | Available contents and a permitted transfer |
| Permission to use the laptop’s microphone | A decision on that laptop |

There is an important distinction between choosing to leave files behind and asking for them but seeing **Waiting for files**. In the second case, conversation history can advance while a source for the contents is unavailable. A visible file card gives Mira something specific to look for. She still needs a device with the data.

Suppose the desktop is about to go into a locked equipment van. The most useful test is to open the clip on the laptop before the van leaves. Successfully pairing the computers would have tested a different part of the job.

## A call has a much shorter life

Mira’s colleague now wants to talk. Both her computers are reachable and have calling enabled. A direct call can ring both. She declines on the desktop to silence it and answers on the laptop.

Declining on one computer dismisses that branch. The other can still answer. On compatible versions, the caller selects the first eligible pickup request it receives and confirms the winning device. That device can start capture. When cancellation reaches the sibling, the sibling stops ringing. It can briefly ring after Mira has answered elsewhere because news of the decision still has to travel.

Why let the caller decide? Imagine two people click the two Answer buttons almost together. Each laptop or desktop knows the time of its own click. Neither has a complete view of the other screen. A single participant already involved in that call can make one selection and tell both devices the result. The price is a moment between pressing the button and receiving confirmation.

After the call ends, opening a sleeping computer does not make an old invitation ring again. A record of an answered call can still travel with account history when supported and enabled. The invitation was useful for seconds. The fact that a conversation took place may be useful for days.

## What stays in the room

At the end of the festival, Mira can give the two computers names that make sense to her. Her colleagues still talk to Mira. The laptop keeps its own device identity, operating-system permissions and manual verification records. A colleague’s familiar display name alone is a poor reason to skip verification on a new machine.

There is a larger consequence to linking. A linked computer holds account authority. Removing a name from a list cannot make a copied secret disappear. A borrowed machine that needs one copy of the programme should receive the programme. Giving it a place inside a personal account would solve a much larger problem than anyone asked for.

The question that opened this story has a pleasingly short answer. Call Mira. Let her choose which computer to answer on. When the question changes to “Will Mira have the clip when the van leaves?”, ask her to open it.

[Linking and synchronization choices](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/link-devices.md) · [Call behavior](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/calls.md) · [Account authority and its limits](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/multi-device-sync-design.md)
