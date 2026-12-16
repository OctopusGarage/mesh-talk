---
date: 2026-12-16
category: Product
kind: Proposal
---

# Should a message be allowed to arrive too late?

The meeting moves to Room 4 at 9:50. A colleague opens a laptop at 10:35, just as everyone is packing up. Would you still want that message to make a sound?

I would want to find the room change in the conversation. It explains why I spent ten minutes in an empty room. I would also resent the buzz. It asks me to make a decision that has already been made for me.

One tempting solution is a timer that deletes the message. That would take away the one thing I still need. Here is a smaller idea for Mesh-Talk. Let a sender suggest when an interruption stops being useful. Give the recipient the last word.

## Two clocks on the same sentence

Write “Room 4 until 10:30” on a card. Hand it to someone at 10:29. Now hand an identical card to someone on the other side of the building at 10:29. The first person can walk through the door. The second has no chance of getting there.

The sender knows when the meeting ends. Only the recipient knows how far away they are. A deadline could be a useful hint about the meeting, but it would be a terrible substitute for a judgment about the person.

I would start with a control on the receiving device, disabled by default. A person could opt in to quiet alerts for expired invitations in one conversation. The sender could attach an explicit date and time to an invitation. The recipient would see both the time and the suggested behavior before opting in. Ordinary messages would stay outside the experiment.

## The notification we would skip

Imagine the recipient has opted in. When an invitation first becomes available on that device, the client would compare its local time with the sender’s suggested cutoff. An arrival exactly at the cutoff would count as late. The experiment would affect only an audible or heads-up alert that the recipient’s existing settings already permitted. It could never turn an alert on.

| First local arrival | Proposed behavior | What the reader would still see |
| --- | --- | --- |
| 10:15, before the cutoff | Follow normal preferences | An unread invitation |
| 10:35, after the cutoff | Skip the interruption | An unread invitation with the cutoff |
| No usable cutoff | Follow normal preferences | The original text |

A quiet invitation should remain in the unread count. Opening it should reveal why the alert was skipped, with a way to turn the experiment off. An automatic “read” receipt would be a particularly bad side effect. Nobody looked at the invitation.

## A failure that looks like success

Set the recipient’s clock twenty minutes fast. Deliver the invitation at 10:15. The laptop thinks it is 10:35 and quietly files a message that could still have saved the meeting.

Encoding a time as an absolute instant would help two people in different time zones agree on what the sender meant. It would do nothing for this laptop. If the device knows its clock is unreliable, the conservative choice is to follow ordinary preferences. An undetected clock error remains possible, especially in the disconnected setting where the feature might be most attractive.

There is a social version of this failure too. A manager could attach a deadline in the past to an uncomfortable announcement, then point out that it was technically available. Limiting the first experiment to invitations narrows the scope, but a sender can still put any text inside an invitation. I would keep sender control out of mandatory notices and make the recipient’s override easy to find. If readers routinely miss the distinction, the design should go.

## A cheaper experiment than changing the protocol

We could test the idea with paper cards and a simulated inbox. Give participants a schedule, a map and several delayed invitations. Use identical invitation text, including the visible end time, in both versions. Alternate which version they see first. One inbox follows their usual alert preferences. The other offers the quiet option. Include a meeting that runs late, a clock that runs fast and an invitation that contains a useful follow-up request.

Before showing either inbox, ask which events each person would still try to attend. Afterwards, ask them to locate the room change, explain why an alert did or did not fire and find the follow-up request. Record missed actionable invitations separately from interruptions they would have dismissed. A lower alert count by itself is almost guaranteed by the design. It would tell us very little.

The alternative worth beating is a line of plain text with a clear end time. It costs the writer a few words and gives the reader the full decision. If the quiet version hides an invitation someone would have acted on, or if people think the sender can erase their history, I would keep the plain sentence and stop there.
