---
date: 2026-12-16
category: Overview
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/link-devices.md, docs/help/topics/calls.md, docs/help/topics/channels.md, docs/help/topics/delivery.md, docs/help/topics/about-mesh-talk.md, docs/help/topics/verify-contact.md, docs/architecture/multi-device-sync-design.md, frontend/src/store/calls.test.ts
---

# One person, two computers and a conversation that follows them

A message can reach one computer, a conversation can follow you to another, and a call can ring both. What does it take to make all three feel like one account?

Halfway through a film festival, the programme editor leaves her desktop running and takes a laptop into the auditorium. Her colleague has a question about the next screening. Which computer should he call?

It would be strange to ask him to keep track of the editor’s movements. It would be stranger still if both computers opened their microphones when she clicked Answer on one of them.

This little scene captures a tension in a messenger that runs on its users’ own computers. We address a person. A particular machine must eventually do the work. Sometimes we want several machines to do it, and sometimes that would be a terrible idea.

Follow three exchanges with the same editor, Mira. Each puts a different meaning on the phrase “send it to Mira.”

## First, decide whose computer this is

Mira created her local Mesh-Talk account on the desktop. Her laptop is hers as well. She wants colleagues to recognize her usual identity when she replies from the auditorium. On the desktop she chooses to keep its account and displays a short-lived linking code. On the laptop she selects that computer, checks the account details and enters the code.

The direction matters. The computer showing the code keeps its account. The one entering it adopts that account, including its login name and password. If the second computer already has a different account, this operation does not merge two independent lives. Check which identity will survive before confirming a switch.

Now imagine the laptop belongs to a volunteer who takes over the auditorium each evening. Mira and the volunteer need the same screening schedule. Do they need the same login? Sharing an account would let the volunteer act as Mira. Separate accounts in a private group give them a shared place for the schedule while preserving who spoke.

That is the first decision I would make when setting up a team. Use account linking for one person moving among computers they trust. Use a group when several people need to work together.

## What the word “same” buys you

Imagine printing two credentials for Mira. One bears the name on her festival badge. The other is the inventory label on the bottom of her laptop. If the label changes when the laptop goes in for repair, the programme should still credit the same editor. If the editor lends someone a computer, the equipment label alone tells you very little about whom to trust.

Mesh-Talk makes a similar distinction. An account is the identity other people address. Each device has its own identity and an authorized relationship to the account. The laptop can represent Mira without pretending to be her desktop. That distinction gives a contact one person to call and gives the software several places to try.

```sequence
How a second computer joins Mira’s account
Desktop | Mira | Laptop
1 > 2 | Show a temporary code
2 > 3 | Check identity and enter code
3 > 1 | Establish a live link
1 > 3 | Adopt the kept account
--- | Selected history can follow
```

The arrows show the decisions a person can observe, with the exchange between devices condensed. The code is valid for two minutes. On the joining computer Mira checks the source and the account identifiers before confirming. Linking requires a working direct connection between the two computers. History synchronization also needs a direct path. A post office that can deliver Mira’s messages cannot take over either job.

A small detail about names matters here. Mira can call the two devices “Edit suite” and “Auditorium” without changing the nickname her colleagues see. Custom device names are private to linked devices by default. If the intended login name belongs to another local user on the joining computer, linking stops. Guessing which person to replace would be a terrible way to resolve a naming conflict.

There is a bigger distinction in group conversations. In an account-authorized group, adding a certified device does not add another Mira to the cast list. Her accepted membership belongs to the account. A group created under older device-only rules may need migration. Linking a computer by itself cannot rewrite the membership rules under which everyone else joined.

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

The rows show one possible evening. For the middle row, assume Mira has enabled history sync and both computers can reach each other. The call happens later, while both are awake and available. The colleague addresses Mira for both the message and the call. Her own computers handle the history transfer.

## Two clocks for the same question

Give the exchange a timetable. At 14:00 the colleague sends the question. Mira’s desktop confirms receipt almost immediately. At 14:05 a stagehand sees the check and assumes that Mira has seen the request. At 14:10 she opens her laptop in an auditorium where the guest network isolates its clients. Only at 14:20 does she reconnect to a network with a path to her desktop.

The times below illustrate one possible run. Assume the desktop retains the message, the laptop has history enabled and no other source reaches it sooner.

```window
Three views of a single message
14:00 | 14:10 | 14:20 | 14:30
Desktop has it | 0 | 30
Laptop awake | 10 | 30
Sync possible | 20 | 30
```

At 14:15 the laptop has been awake for five minutes. The sender has had confirmation for nearly fifteen. Both facts can be true while the laptop still lacks the question. At 14:20 the route opens. The diagram deliberately leaves the completion time unspecified. An opportunity to transfer history tells us nothing about how much history is waiting.

Would it be safer to postpone the sender’s check until every linked computer confirmed the message? Add an editing machine in a locked storeroom, powered down until next month. A rule requiring every computer would leave a message pending for weeks even if Mira were replying to it from the auditorium. It would also make her private choice to keep a spare computer affect everyone who writes to her.

Account receipt makes a narrower, more useful promise. If the stagehand needs a decision before changing a sign, the right signal is an answer from Mira. “Yes, move the Q&A” carries information the software cannot infer from any collection of device receipts.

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

## A private notebook has a different audience

Mira also keeps a running list of introductions in **Message Yourself**. She can start it on a single computer, then bring eligible retained notes to a linked laptop. It looks much like another conversation. Its audience is one account, even as more devices become able to read it.

Suppose she types a draft, decides it is wrong and clears the text. Her laptop has been asleep since she typed the first version. When it returns, an empty field on the desktop is ambiguous. Did nobody ever start a draft? Did the user clear it? Or has the draft simply failed to arrive?

That ambiguity is why a deletion can itself be a piece of information worth keeping. Under history synchronization, draft deletions retain a record of the removal. Such a record is often called a tombstone. It gives another device something explicit to reconcile against the stale text. The same general problem appears when a person removes a favorite. A list of what exists right now cannot, on its own, explain what deliberately went away.

A local cleanup has a different audience again. Deleting a conversation locally does not recall everyone else’s copies. For the editor clearing a machine after a festival, this is a reason to ask which action she wants to take. Tidying her sidebar, removing an account favorite and asking other participants to recall a message are three separate decisions.

## A call has a much shorter life

Mira’s colleague now wants to talk. Both her computers are reachable and have calling enabled. A direct call can ring both. She declines on the desktop to silence it and answers on the laptop.

Declining on one computer dismisses that branch. The other can still answer. On compatible versions, the caller selects the first eligible pickup request it receives and confirms the winning device. That device can start capture. When cancellation reaches the sibling, the sibling stops ringing. It can briefly ring after Mira has answered elsewhere because news of the decision still has to travel.

Why let the caller decide? Imagine two people click the two Answer buttons almost together. Each laptop or desktop knows the time of its own click. Neither has a complete view of the other screen. A single participant already involved in that call can make one selection and tell both devices the result. The price is a moment between pressing the button and receiving confirmation.

After the call ends, opening a sleeping computer does not make an old invitation ring again. A record of an answered call can still travel with account history when supported and enabled. The invitation was useful for seconds. The fact that a conversation took place may be useful for days.

## The awkward second after Answer

Slow down the part of the call just before the microphone opens. Suppose Mira clicks Answer on the laptop. Nothing seems to happen, so she reaches toward the desktop. Which click should count if the first request was delayed?

An attractive design would let each computer start capturing audio immediately and stop the loser once it hears from the caller. That saves a round trip on the winning computer. It also opens a microphone in a room that might never join the conversation. The difference is especially visible in a shared edit suite where other people are talking.

```sequence
One possible race on compatible devices
Desktop | Caller | Laptop
2 > 1 | Invite desktop
2 > 3 | Invite laptop
3 > 2 | Request pickup
2 > 3 | Grant pickup
2 > 1 | Cancel sibling branch
--- | Of Mira’s devices, only the laptop starts capture
```

This is one ordering of events at the participants. The grant and cancellation can take different routes and arrive in a different order. The desktop might learn that it lost while the laptop is still waiting for permission to start. Even the selected computer can fail later if the operating system denies microphone access.

One of the project’s call tests deliberately withholds the grant. It advances a simulated clock by six seconds after the incoming invitation is accepted. At that checkpoint the test expects two pickup requests and zero attempts to open the microphone or camera. Then it supplies the matching grant, advances the clock again and checks that the request count stays at two while capture has been requested once.

A companion test asks a more uncomfortable question. What if a grant arrives from a different person, or the real caller cancels the invitation before its own delayed grant arrives? In both situations the test requires capture to stay closed. The software needs to recognize the right caller, the right call and a decision that is still live.

These tests count requests to a simulated media interface. The six-second checkpoint comes from a simulated clock. It provides no measurement of call setup time. A physical microphone, a slow operating-system permission dialog and a route that disappears during negotiation each deserve their own checks.

The product consequence is visible in the call history. A person can accept a call that never connects. Duration starts when the connection succeeds. Recording every press of Answer as a conversation would tell the next shift that Mira and the stagehand spoke even if neither heard a word.

## What stays in the room

At the end of the festival, Mira can give the two computers names that make sense to her. Her colleagues still talk to Mira. The laptop keeps its own device identity, operating-system permissions and manual verification records. A colleague’s familiar display name alone is a poor reason to skip verification on a new machine.

There is a larger consequence to linking. A linked computer holds account authority. Removing a name from a list cannot make a copied secret disappear. A borrowed machine that needs one copy of the programme should receive the programme. Giving it a place inside a personal account would solve a much larger problem than anyone asked for.

The question that opened this story has a pleasingly short answer. Call Mira. Let her choose which computer to answer on. When the question changes to “Will Mira have the clip when the van leaves?”, ask her to open it.
