# What earns a message its check mark?

In one of our tests, a device signs a perfectly valid announcement. Its account certificate checks out. Its signing key matches the one we expect. We still reject the delivery receipt.

To see why, start with a small interface decision. You send “The loading bay has moved to Gate 4” to a colleague. Seconds later a check mark appears. What would you bet on the strength of that mark? Would you stop trying to reach them? Would you send a truck to the new gate?

In Mesh-Talk the check means the recipient account has confirmed receipt. The driver might still be looking at an old printout. The tricky part of implementing even that modest promise is deciding which evidence counts when several devices and several routes can answer.

## One conversation, several obligations

Say you have a workstation and a laptop. Your colleague has two linked computers. The conversation list shows one name. Underneath it, the Rust core may be handling work for several individual devices, including a copy for your other computer.

Imagine the first response comes from your own laptop. A rule as simple as “a peer has acknowledged the message” would put a check beside Gate 4 before a single byte reached the other side of the loading bay.

The sender therefore records which destinations belong to the outgoing work and which ones can establish recipient receipt. The original send fixes that information. A later look at the list of nearby devices cannot reconstruct it safely. People link computers, leave networks and return under different addresses.

Two levels of bookkeeping survive that distinction. The conversation can report that the other account has received the message. The delivery worker can still have work outstanding for another device. Clearing the entire queue when the first check appears would silently lose that work.

## The fastest reply can be the least useful one

When permitted, direct delivery and an upload to a post office can proceed concurrently. Waiting to declare a recipient offline first would add a delay to every ambiguous handoff. It would also ask presence information to settle a question it cannot answer reliably.

Consider one possible order of events.

1. The sender saves the outgoing work. The conversation can show the message while it is pending.
2. A nearby post office accepts an encrypted envelope. Its reply arrives almost immediately.
3. The recipient’s computer validates the direct copy, saves its receive state and returns a confirmation.
4. The sender checks that confirmation against the original outgoing work and records the result.
5. A retry that was selected before step four gets a chance to run.

Step five is where a fast system can do unnecessary work. A worker might be holding a snapshot that still says “outstanding.” Before opening another relay connection it has to ask whether that exact destination still needs delivery. Otherwise a successful confirmation can race with its own retry.

If the order reverses and the recipient answers first, a late office reply cannot move the conversation back to awaiting receipt. The two replies answer different questions.

| Signal reaching the sender | What can safely change |
| --- | --- |
| Local write completes | Show the outgoing message as pending |
| A linked device receives a copy | Advance that device’s own work |
| A post office acknowledges the envelope | Record custody for the matching destination |
| A verified recipient confirmation arrives | Show account receipt and retire the matching work |
| An older relay reply arrives later | Preserve the stronger confirmation |

## A valid signature on the wrong evidence

Open [the receipt authentication test](https://github.com/OctopusGarage/mesh-talk/blob/main/crates/mesh-talk-core/src/node/delivery_receipt_tests.rs) and look for `proof_requires_device_signed_account_and_exact_immutable_eligible_target`. It changes one detail at a time across thirteen cases.

Some changes are easy to spot. A signature byte is flipped. A different conversation ID is substituted. A destination loses its eligibility to confirm receipt. A file manifest takes the place of a message.

Case eleven is more interesting. The fixture keeps Bob’s signing key and changes the key used for key agreement. It creates a fresh announcement and explicitly checks that the announcement verifies. That assertion is essential. Without it, the test could succeed simply because its input was malformed.

Now there are two true statements. The signature is valid for the announcement in front of us. The device identity described by that announcement differs from the complete identity selected for this delivery.

Only the second statement answers the question the sender needs to resolve. The receipt cannot retire the original work. This is why “verify the signature” is an incomplete description of a delivery protocol. You also need the earlier decision that gives the signature meaning.

Here is the key part of case eleven, condensed to show the substitution. The first argument keeps the signing secret from the original device. The second supplies different key-agreement material.

```rust
let substituted =
    DeviceIdentity::from_secret_bytes(f.bob.secret_bytes().0, [8; 32]);
proof = Announce::new_with_account(
    &substituted, &f.bob_account, "changed DH", 2
);
assert!(proof.verify());
```

A check that compared only the signing key would miss exactly the change this fixture introduces. A check against the original complete destination has enough information to reject it.

## What the desktop can honestly show

The desktop receives local observations from the worker. **Attempting** means work was admitted for a particular destination. **Retry scheduled** means a local attempt ended and the scheduler recorded another opportunity. Neither observation lets the desktop see the far side of a disconnected network.

An office receipt can justify a quieter retry schedule for that particular event and device. Applying the same quiet period to every message for that colleague would delay the next urgent instruction. The [delivery runtime contract](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network-design-reference.md#runtime-delivery-observations) limits that effect to the work for which there is evidence.

You can see the distinction in a direct conversation. Select the clock beside a pending message. A report of a timed-out exchange describes an attempt your device made. The colleague could be online with a perfectly healthy connection to someone else.

There is a similar question about fairness inside the queue. Suppose an unreachable device has accumulated a hundred pending events. Selecting the oldest destination over and over could delay unrelated healthy peers. The [outbox tests](https://github.com/OctopusGarage/mesh-talk/blob/main/crates/mesh-talk-core/src/node/delivery_store_tests.rs) exercise rotation across messages and destinations and reconstruction of outstanding work after a restart. Those properties are difficult to see in a two-person demo where every device is online.

## Back at the loading bay

If the check appears beside a file, the confirmed item is the file offer. The driver might have the card but lack the drawing. If the instruction depends on a particular revision, ask which gate appears on the drawing they opened.

There is a useful design test here for any messaging interface. Write down the sentence you expect a person to infer from an icon. Then let the fastest possible participant reply first. If your own second laptop can turn that sentence into a lie, you have found a bug before drawing a single pixel.
