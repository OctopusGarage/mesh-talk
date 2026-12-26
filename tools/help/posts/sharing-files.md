---
date: 2026-12-16
category: Overview
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/send-files.md, docs/help/topics/channels.md, docs/help/topics/link-devices.md, docs/help/topics/delivery.md, docs/help/topics/post-offices.md, docs/network/post-office-metadata-privacy.md, docs/architecture/attachment-transfer.md
---

# Where does a file go after you send it?

Five minutes before a screening, the projectionist needs the corrected subtitles. Tomorrow’s crew needs the same file after the editor has gone home. One small difference in the handoff decides whether they can get it.

Both requests might come from the same person in the same conversation. The difference is what should happen after the two people close their laptops.

For the next screening, the editor can stand beside the projectionist, watch the subtitle file arrive and check the first line together. Tomorrow morning, neither of them will be in the building. The next crew will need to find the right version, understand why it changed and get a usable copy from somewhere.

In a private conversation Mesh-Talk offers two ways to send a file. Groups use standard transfers. The simplest way to choose between them is to imagine the next person who will look for it.

## A handoff you can watch

At 6:55 the editor has one small file. The projection computer is online. In a private conversation she chooses **Direct**, selects the intended device and sends the file with encryption on. The projectionist has two minutes to choose **Save as** and give it a new name.

Choosing the device is worth the extra moment here. If a person has several available computers and the sender leaves the choice open, the first device to accept can receive the file. An assistant answering on a laptop in the lobby would make for an entirely successful transfer to the wrong room.

Direct transfer needs compatible devices with a working connection between them. It can run on a LAN or over a reachable routed connection. The progress panel belongs to the current session. If the connection breaks halfway through, the sender has to send the file again. A post office cannot carry this transfer later, and a linked computer cannot fetch it out of conversation history.

That last point is easy to misunderstand. The file the projectionist saved can remain on the computer. What disappears is the opportunity to treat the conversation as a source for another download. Direct transfer gives the sender no power to erase someone else’s saved copy.

## A handoff that has to outlast the people in the room

At 7:15 the editor has time to assemble tomorrow’s folder. She attaches it to the crew’s private group using **Standard · Encrypted** and adds a message explaining the correction. Assume tomorrow’s crew already belongs to the group. An existing member starting work later can look for the exchange in context. Someone invited for the first time tomorrow would need a fresh handoff. The initial history shared with new members excludes attachment contents.

A standard attachment gives the conversation a record of the offer. The receiving device still has to obtain the contents. It may need the user’s approval. It also needs space and a source that is allowed to supply the data.

```paths
Follow the subtitles through two different sends
Direct session | Editor > Booth computer
Standard offer | Editor > Group history > File card
Standard contents | Eligible source > Crew computer > Saved folder
```

The last two rows belong to the same standard send. They can finish at different times. The distinction becomes very visible when a member opens the group on a newly linked laptop. The card might be right there beside the editor’s explanation while the folder is still missing.

The word “direct” can cause some confusion here. A standard attachment can travel straight between two computers on the LAN too. Choosing the Direct option changes how long the handoff lives and who can recover it later. Looking at the network cable tells you very little about that choice.

## The file has three lives

A good way to understand a standard transfer is to put three objects on a desk. There is the editor’s working folder, a packing slip that describes one particular shipment and the material packed for that shipment. Only the first object should change when the editor continues working.

The digital packing slip is called a manifest. It describes the transfer and gives the receiving software a way to check what belongs to it. The message places the offer in a conversation. The file contents can be much larger, arrive in pieces and survive on a different schedule.

Imagine that at 7:16 the editor adds an interview transcript to the original folder. Should a colleague who starts downloading at 7:20 receive it? Quietly changing the shipment would mean two people could open the same message and get different screenings. Worse, a person resuming a download might assemble the beginning of one revision and the end of another.

A standard send fixes the material being offered. The editor can keep working, but distributing the transcript requires a new handoff. This is also why a file card that survives on a laptop is valuable even if the laptop has none of the contents. It describes which version the laptop should be looking for.

```sequence
A standard handoff with approval enabled
Editor | Crew laptop | File store
1 > 2 | Send the offer
--- | The card is already visible
2 > 1 | Accept this transfer
1 > 2 | Supply missing pieces
2 > 3 | Save the verified copy
2 > 1 | Report the device result
```

The diagram shows one successful exchange with a reachable sender. The file store is the crew computer’s own destination. The diagram leaves out retries and combines several local steps. An acceptance authorizes work. A receipt for the contents and a successful save at the requested destination answer separate questions. An unwritable destination can still ruin an otherwise good evening.

## Why a second copy changes the morning

Consider two versions of closing time. In both, the editor sees the folder in the conversation and takes her laptop home.

In the first version, the crew saw the offer, but the last piece of the folder never left the editor’s computer. No post office received that piece either. Tomorrow’s crew can read the correction and see the filename. The only source for that missing piece is on a train.

In the second version, the booth computer accepted the transfer, obtained the full folder and stayed on. It belongs to an authorized group member who allows sharing, retains the required data and keys, and can serve attachments on that network. A returning member with the right access and recovery settings can request the missing contents from it. The editor can stay on the train.

An eligible post office offers another possibility. It can hold encrypted contents for later pickup if storage, policy and connectivity allow. The sender needs evidence that the office actually took the contents before relying on it. An acknowledgement for a message alone leaves the most expensive part of the handoff in doubt.

There is also a calendar problem. For an encrypted attachment over 64 MiB, current short-term custody normally ends three days after the signed offer, or sooner if the message expires earlier. Imagine sending a large screening folder on Friday afternoon for a Tuesday rehearsal. The conversation may still contain the card on Tuesday even though the office’s copy of the contents has expired. An authorized computer that kept the folder could still help.

For a festival archive, I would arrange a separate, managed copy of the approved programme. A few days of convenient pickup and a promise to keep a film for years are very different commitments.

## Why two half-copies can add up to half a file

Suppose the crew computer has already received the first four pieces of a twelve-piece file. The editor disconnects. Two permitted sources remain. Each advertises six pieces. Is that enough to finish?

The answer depends on which six. In this simplified example each column stands for the same piece across all three rows. A filled square means the device holds a usable piece of that version. Assume all three devices are reachable and authorized to participate.

```pieces
Two sources with the same gap
Crew | 111100000000
Source A | 000011111100
Source B | 000011111100
```

There are sixteen filled squares in the picture and only twelve pieces in the file. Pieces eleven and twelve are missing everywhere. Leaving both sources running until morning will not make them appear.

Now change the contents of Source B while keeping its total at six pieces.

```pieces
Two sources that can finish the job
Crew | 111100000000
Source A | 000011111100
Source B | 000000111111
```

Source B duplicates four pieces that A has. Its two unique pieces make the entire file recoverable in principle. A request can still fail because a laptop sleeps or a sharing policy changes. The drawing answers the narrower question of whether the missing material exists among the available sources.

This is a teaching example. It describes the information needed for recovery, without assuming every transfer mode fetches arbitrary pieces in parallel. In particular, two post offices that retain the same initial portion of a large file cannot supply the missing end simply by combining their copies.

The distinction suggests a useful question for the crew to ask at closing time. Instead of “How many machines got some of the folder?”, ask “If the editor leaves now, can the remaining authorized sources supply every piece we still need?” For an important screening, a verified complete copy on the intended computer is a much easier condition to establish.

## What a progress bar has to remember

Pull the power on a laptop while its progress bar reads 80 percent. On restart, the screen can be redrawn in a fraction of a second. Reconstructing what the computer can safely skip takes more care. A piece that once passed through a network buffer may never have reached storage. A file on disk might have its final size because the application reserved the space in advance.

In Mesh-Talk’s standard encrypted path, pieces travel as signed encrypted records. The receiver can use committed records and their stored data to recover progress. In the standard plaintext path, a receiver can use a map with one bit per piece, backed by synchronized file ranges and pages of digests signed by the original author. A digest is a short value calculated from the data. It gives the receiver a way to check a piece supplied by another machine against what the author offered.

Those designs preserve different evidence of the same fact. The next attempt should skip work only when it can account for data it already holds. The twelve columns above are a useful mental model for that decision.

There is a less obvious consequence for disk space. A packed folder may have to coexist with the extracted files while the result is being saved. A computer with just enough free space for the finished folder can still run out during the handoff. Look at the storage available for receiving as well as the destination for the final copy. If a download pauses, freeing space may save a substantial amount of work.

## What does encryption cost in this example?

Someone working against a deadline will eventually ask whether to turn off encryption. There is a real performance question here, and a very small set of measurements that can help frame it.

The project recorded standard transfers on a single Apple M2 Mac over loopback. The clock ran from sending through verified save. Each bar shows the median of four transfers for that combination of size and mode. The two ends were on the same computer, so there was no crowded auditorium Wi-Fi in the path.

```bars
Median seconds from send to verified save
16 MiB · encrypted | 3.21
16 MiB · plaintext | 0.95
64 MiB · encrypted | 12.80
64 MiB · plaintext | 2.60
```

At 64 MiB the difference in the medians was 10.20 seconds. It would be tempting to call all ten seconds the cost of the cipher. The two paths also package, verify and store the data differently. This experiment timed the whole operation. It cannot isolate how much time any one of those steps consumed.

Now give the venue a hypothetical link carrying at most 2 MiB of payload per second. Just moving 64 MiB across that link takes at least 32 seconds. We cannot add 32 to either bar and call it a prediction, because transfer and processing can overlap. We can say that a 2.60-second finish is impossible on that link. A benchmark on a single computer is a poor schedule for opening night.

The privacy decision is easier. In plaintext mode, observers on the data path and a post office handling the contents can read material that might include names inside a packed folder. Integrity checks help detect changes. They offer no secrecy. A public trailer and a directory containing unreleased subtitles and contributor details deserve different treatment. For the screening folder, I would leave encryption on and start the transfer earlier.

## Which version did we send?

The morning crew calls. “We opened the file called final. Did you fix the first line?”

The editor opens the original on her laptop and sees the correction. That is reassuring until she remembers editing it again after sending the folder. A file path points to whatever occupies that location today. A standard attachment represents the version sent at the time.

On the sending computer, revealing the original and choosing **Save sent copy as…** serve different purposes. The first helps the editor continue working. The second lets her inspect what she actually sent, if the sent copy is still available. Other computers do not receive her local path.

For this handoff, I would put the revision in the opening line of the subtitle file and ask the crew to read it from the copy loaded into the player. A checksum could establish that the two files match. It could not establish which one the projection software opened.

## Before the last person leaves

There are three useful questions for the evening crew. Each has a different person who can answer it.

| Question | Where to look |
| --- | --- |
| Did the intended device accept the offer? | Check that device’s response on the standard file card. |
| Did the complete contents arrive? | Look for Received on the intended device’s receipt, then check the saved destination. |
| Will tomorrow’s screening use the correction? | Ask the operator to open the saved version in the player and read back the first line. |

For a group attachment, expand **Member device receipts** to see reported outcomes from compatible devices. Reports can lag when a computer disconnects. If a download has stalled, check approval, free space and the availability of a permitted source before sending another copy. An interrupted standard download can resume when the missing data becomes available.

At 6:55, sending one file to one waiting computer solved the problem. At 7:15, the most important decision was who would still have a copy at breakfast.
