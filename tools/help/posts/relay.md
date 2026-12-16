---
date: 2026-12-16
category: Product
kind: Case study
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/post-office-metadata-privacy.md, crates/mesh-talk-core/tests/post_office_offline.rs, docs/help/topics/post-offices.md, docs/help/topics/send-files.md, docs/help/topics/delivery.md
---

# What the post office knows about your night shift

At 4:58 pm a technician sends a handoff. At 5:00 she shuts down her laptop. The next shift starts at six. In the meantime, a machine in a cupboard knows that someone left something.

What, exactly, can the person who runs that machine learn? The easiest way to answer is to follow one message through the hour when neither laptop is online.

## 4:58 pm · A message gets two identities

The technician writes “Check pump three before restart.” Her device creates a signed event. The original record carries information the receiving application needs, including the author, conversation, timestamps and references to earlier events.

Sending that whole record to a storage operator with only the sentence encrypted would leave a revealing index. The operator could sort events by conversation, identify a change in membership and follow the links between messages. A confidential sentence inside a legible group history would tell a substantial story.

Mesh-Talk wraps the signed event inside a second event for the post office. The inner record goes into authenticated ciphertext. The outer one has a pseudonymous signing identity and an opaque mailbox identifier. Its kind is always `Message`. Its parent list is empty. Its logical and wall-clock timestamps are zero.

That last detail sounds more powerful than it is. A machine that accepts a connection at 4:58 can observe that it happened at 4:58.

## 4:59 pm · The receipt gets lost

Suppose the post office saves the envelope and the connection drops before the sender gets a reply. The sender faces an uncomfortable choice. Give up and risk losing the handoff, or try again and risk storing it twice.

Both endpoints can derive the mailbox from their device keys and identities. Separate derived keys serve the distinct jobs of encryption, nonce derivation and signing. Within a given mailbox construction, the same signed inner event produces the same outer event on retry. The office can recognize a duplicate without reading the sentence.

A second handoff with identical text is a different signed event. It deserves its own place in the queue. That difference between resending an event and sending the same words again is also what makes it possible to retry after an ambiguous connection failure.

The [envelope design](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/post-office-metadata-privacy.md) describes the key derivation and the checks the receiving device performs. One especially consequential choice is how widely a mailbox identifier can be recognized.

## 5:00 pm · The cost of moving a copy between offices

In the relay-specific format, the office’s public key participates in derivation. A copy prepared for one office is specific to it. For eligible clients using bridge discovery, the federation format also gives trusted offices a common opaque mailbox identifier. That helps them exchange copies for the same destination.

It also gives cooperating observers a way to recognize the same mailbox across those offices. A pseudonym that means nothing to a human can still be an excellent database join key.

The size of the envelope leaks information too. Padding groups encrypted objects into six buckets from 512 bytes through 60 KiB. Objects in the same bucket are harder to distinguish by exact length. A stream of large chunks remains distinguishable from a single short exchange. Timing, packet count and connecting IP addresses remain observable.

An office run by a colleague may be a reasonable choice for shift notes. A worker whose safety depends on concealing a relationship with another person faces a very different decision.

| Observation | Stored envelope | Visible during exchange |
| --- | --- | --- |
| When it happened | Timestamp fields are zero | Arrival time can be logged |
| Who connected | Pseudonymous outer author | Immediate peer’s identity and IP address, which may belong to a forwarding office |
| What was sent | Constant outer kind | Size bucket and packet count |
| Large encrypted attachment body | Separate mailbox with a public short-retention marker and UTC deadline | Transfer volume and timing |
| Which messages belong together | Opaque mailbox ID | Repeated access to that mailbox |

For a simple thought experiment, imagine the technician sends a small note at five every afternoon. One Friday the same mailbox receives a long burst of padded objects. In an ordinary encrypted mailbox, volume alone cannot tell the operator whether the burst represents an emergency or a routine change of shift. They can still tell that Friday differed from Thursday. That may be sensitive in its own right.

## 5:30 pm · Pull the plug

Assume the sender saw an office receipt before leaving. Now the cupboard loses power. The receipt remains accurate. It records a successful handoff to that office at an earlier time. It says nothing about whether the next shift can reach the copy.

The ordinary mailbox expires as a whole 30 days after its first event arrives. A note deposited on day 29 could have only a day left. Neither a later deposit nor a federated transfer resets that clock. Capacity pressure can evict the mailbox sooner. For a critical shift handoff, agree on a fallback if the receiving technician has not acknowledged it by a specific time.

There is an especially easy trap when the handoff includes a large attachment. An encrypted file above 64 MiB uses a separate body mailbox. The office sees its short-retention marker and absolute deadline. The default is three days from the signed offer, capped by earlier message expiry. Pickup still depends on relay support, available bytes and the recipient’s acceptance policy. The file card follows ordinary retention. Plaintext transfers can expose names and contents. The technician who returns after a long weekend could see the message and still need another source for the file. Check the [file card’s custody deadline](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/send-files.md) before assuming the general retention ceiling applies.

## 6:00 pm · A test with no shortcut

The [offline delivery test](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/crates/mesh-talk-core/tests/post_office_offline.rs) uses separate state directories for the sender, recipient and office. The recipient verifies the sender before going offline. The sender leaves a direct message. A separate observer with mailbox keys derived from the test identities checks its encrypted wrapper. The sender then creates a private channel and sends a channel message. The observer checks that second wrapper too. That proves custody within the scenario. We still need a recipient.

Then it shuts the sender down **before** the recipient restarts. If the sender stayed online, direct synchronization could make a broken post office look healthy.

This integration test is ignored by default. When explicitly run, it requires the restarted recipient to print both expected messages under the sender’s identity. It then reopens the stopped office’s store and checks for both durable wrappers and the absence of the two original events. These assertions cover the fixture’s two messages. They cannot tell us what an operator logged outside the store.

On pickup, the recipient checks the outer signature, the encrypted object and the original signed event. Conversation rules still apply. A machine that can store an envelope cannot use that privilege to enroll itself in the conversation.

If tonight’s instruction matters, ask the next shift to reply with the pump number. That reply answers a question no storage receipt can settle.
