---
date: 2026-12-16
category: Engineering
kind: Case study
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: crates/mesh-talk-core/tests/channel_peer_recovery.rs, docs/help/topics/channels.md, docs/help/topics/send-files.md, docs/help/topics/history.md
illustration: handoff
---

# When the sender closes their laptop

Alice has quit the app. Carol missed the message. Bob is the last person online with a copy. The next line of our recovery test shuts him down too.

Imagine three people reviewing a floor plan. Alice posts a correction while Carol is away. Bob sees it. Alice closes her laptop and boards a train. An hour later, Carol opens the conversation and sees **“Move the door 40 cm to the left.”**

Look closely at that line. It should still be attributed to Alice. The device that supplied it may belong to Bob. And if Alice attached a revised drawing, the person who can supply the drawing might be someone else entirely.

There are three questions hiding in one chat bubble. Who wrote this? How did this copy get here? Can I open what came with it?

## The test that would have fooled us

Suppose we left Alice running, brought Carol back online and waited for the correction to appear. A completely broken implementation of member recovery could pass. Carol might have obtained the message directly from Alice.

So we take Alice out of the experiment. That closes one loophole. If Bob stays running, however, he might be holding a pending send in memory. The experiment would work until the office lost power or Bob installed an update.

This is where `drop(bob)` earns its place. The [three-process test](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/crates/mesh-talk-core/tests/channel_peer_recovery.rs) is ignored by default. When run explicitly, it creates a moment when **all three processes are gone**. The only useful state left is what the devices saved.

Here is the sequence. The two odd-looking strings are the actual message bodies in the test.

1. **Establish a shared past.** Alice creates the group and sends `joined-marker`. Carol has to receive it before her process exits. Otherwise a failed invitation could look like failed recovery.
2. **Create a hole in Carol’s history.** Alice sends `sender-gone`. Bob has to report the message under Alice’s identity. Carol is still offline.
3. **Remove every live source.** Stop Alice and Bob. Open Bob’s retained history from disk, find the second message and save its event ID.
4. **Bring back just two identities.** Restart Bob and Carol from their own keystores. Check that both identities survived. Alice stays off.
5. **Close Carol again.** Read her saved history and look for the exact event ID found on Bob’s disk, along with the expected text.

| Checkpoint | Alice | Bob | Carol |
| --- | --- | --- | --- |
| Group established | Sends marker | Online | Sees marker |
| Correction sent | Sends event | Sees event | Offline |
| Cold restart boundary | Offline | Offline | Offline |
| Recovery | Offline | Back online | Sees event |
| Disk inspection | Offline | Online | Offline |

That final shutdown is easy to overlook. A screen can briefly display a message that disappears on restart. Opening Carol’s history after closing the process tests a stronger claim.

The final assertion is small enough to read in full. In this excerpt, `recovered` comes from Carol’s closed store. The `event_id` on the right came from Bob’s.

```rust
assert!(
    recovered
        .iter()
        .any(|entry| entry.id == event_id && entry.text == b"sender-gone"),
    "Carol recovered Bob's exact replica"
);
```

The assertion asks whether that exact copy exists. It would also pass if two copies existed. To test for duplicates you would need to count matching entries. The distinction is worth making before using this test as evidence for a stronger delivery guarantee.

## Why compare IDs when the words match?

Consider a much less distinctive correction. Alice writes “Approved” against one drawing on Monday and again against a revised drawing on Tuesday. A comparison of the two strings would collapse a decision the team needs to keep separate.

Now invert the example. Two people supply Carol with copies of Monday’s approval. Giving each transfer a fresh identity would turn a single decision into two apparent approvals.

Mesh-Talk retains signed events. An event has an identity that travels with it. Bob can supply Alice’s event without composing a new message on Alice’s behalf. The test checks both the authorship Carol sees and the identity of the stored record. Each catches a different class of mistake.

## Which history can Carol recover?

Bob must be reachable, retain the events and necessary keys, and permit sharing. Carol must have recovery from other members enabled. Carol still needs authority to read that part of the conversation. In an account group, an invitation can make group information visible before acceptance. It does not hand over the sender keys. A removal ends that membership grant. Inviting the same account again creates a new decision about access.

This matters at the point where a team changes membership. Someone who missed a meeting while already in the group and someone who joined this morning might both open an empty conversation. For a new member who accepts an invitation, the owner can share selected eligible text as a separate encrypted history copy under the group’s policy. That copy excludes attachment contents and old sender keys. Carol was already a member when Alice sent the correction. A useful recovery algorithm has to preserve that distinction even if Bob has every byte.

The [group history settings](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/channels.md#share-retained-history) give Bob a separate choice about contributing his copy. Turning sharing off stops his device helping others recover. He can still receive his own authorized history.

## What the source label can tell you

The source icon describes how this device first obtained the message. In the test we can infer Bob’s role because he is the only other process running during recovery. The assertion checks the stored event. It never inspects the icon.

So if Alice comes home, connects and exchanges the same event, Carol can still see that another member supplied her copy. Bob’s own device may show a different source for the same event. Both observations are correct.

There is a limit to this small piece of history. It cannot reconstruct every machine the event passed through. It cannot tell Carol whether Bob still has a copy today.

## Now try it with the drawing

The test above uses text. Adding an attachment introduces another failure that the text test cannot detect. Use a new drawing that Carol has never downloaded. Have Bob download it while Carol is offline, then disconnect Alice and exclude other sources, including post offices. Leave history sharing enabled. Set attachment assistance to **Automatic** on Bob’s device and check that group preferences actually show a pause on a restricted network. Bring Carol back with attachment fetching enabled. Approve any pending transfer on her device in both rounds so a consent prompt cannot explain the difference. Compare with a second fresh drawing under unrestricted conditions.

Carol may get the correction and its file card while the actual drawing remains unavailable. Before changing any group permissions, check the source device’s network policy and whether it still has the file. If the drawing becomes available later, open it and check the revision inside.

For the team standing in front of the door, that last check is the one that counts.
