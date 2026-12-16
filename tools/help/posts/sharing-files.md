---
date: 2026-12-16
category: Overview
revision: bdbf0f2040c550041afeb8ff06d6d3220ebd6c05
evidence: docs/help/topics/send-files.md, docs/help/topics/channels.md, docs/help/topics/link-devices.md, docs/help/topics/delivery.md, docs/help/topics/post-offices.md, docs/post-office-metadata-privacy.md
---

# Where does a file go after you send it?

The projectionist needs a corrected subtitle file on one computer in the next five minutes. Tomorrow’s crew needs the entire screening folder, including those same subtitles. Would you send the file the same way twice?

Both requests might come from the same person in the same conversation. The difference is what should happen after the two people close their laptops.

For the next screening, the editor can stand beside the projectionist, watch the subtitle file arrive and check the first line together. Tomorrow morning, neither of them will be in the building. The next crew will need to find the right version, understand why it changed and get a usable copy from somewhere.

Mesh-Talk offers two ways to send a file. The simplest way to choose between them is to imagine the next person who will look for it.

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

## Why a second copy changes the morning

Consider two versions of closing time. In both, the editor sees the folder in the conversation and takes her laptop home.

In the first version, everyone else saw the offer, but nobody finished receiving it. No post office took custody of the contents. Tomorrow’s crew can read the correction and see the filename. The only usable source is on a train.

In the second version, the booth computer accepted the transfer, obtained the full folder and stayed on. It belongs to an authorized group member who allows sharing, retains the required data and keys, and can serve attachments on that network. A returning member with the right access and recovery settings can request the missing contents from it. The editor can stay on the train.

An eligible post office offers another possibility. It can hold encrypted contents for later pickup if storage, policy and connectivity allow. The sender needs evidence that the office actually took the contents before relying on it. An acknowledgement for a message alone leaves the most expensive part of the handoff in doubt.

There is also a calendar problem. For an encrypted attachment over 64 MiB, current short-term custody normally ends three days after the signed offer, or sooner if the message expires earlier. Imagine sending a large screening folder on Friday afternoon for a Tuesday rehearsal. The conversation may still contain the card on Tuesday even though the office’s copy of the contents has expired. An authorized computer that kept the folder could still help.

For a festival archive, I would arrange a separate, managed copy of the approved programme. A few days of convenient pickup and a promise to keep a film for years are very different commitments.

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

[File sharing and recovery at publication](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/send-files.md) · [Group sharing choices](https://github.com/OctopusGarage/mesh-talk/blob/bdbf0f2040c550041afeb8ff06d6d3220ebd6c05/docs/help/topics/channels.md)
