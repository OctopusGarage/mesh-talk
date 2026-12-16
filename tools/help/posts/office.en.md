# How to rehearse an internet outage without fooling yourself

A room full of people can keep chatting after someone pulls the uplink and still be unprepared for an outage. Try closing both apps and starting again.

The first exchange might have reused a connection established while everything worked. An emergency plan has to cover the person who arrives twenty minutes late, opens a laptop and needs to find the rest of the team.

This exercise separates those situations. It uses two computers, an isolated test network and one small document. A third computer gives you a way to test what happens when a person misses part of the conversation.

## Write the pass condition before touching the router

Imagine a print shop. At the start of a shift, the operator needs the current production sheet. The designer needs to know which revision the operator opened. Seeing a colleague in the contact list would be a poor rehearsal for that job.

Make two harmless files with the same name in different folders. Put **Run 14 · blue stock** inside the first and **Run 15 · white stock** inside the second. The operator should not know the second phrase in advance. Using the same filename forces both people to check the document itself.

Use a spare router or a network approved for testing. Leave production equipment alone. Install Mesh-Talk on each computer beforehand and create separate local accounts. An installer you can only download after the internet fails is already a problem worth finding.

## Round one · Establish a baseline

Connect both computers to the test network. Confirm that the two people can see one another, then compare their full contact safety numbers in person. Open a direct conversation. Send Run 14 with encrypted transfer enabled and have the operator reply with the phrase inside.

Record which machines were used, whether they were wired or wireless, and whether either participant had another working network connection. A laptop using a phone hotspot alongside office Wi-Fi introduces an alternative explanation for a successful exchange.

If this first round fails, leave the uplink alone. You have a reproducible problem under normal conditions. Open **More → Connection** on both devices and check for a usable local interface and listening endpoint.

## Round two · Change exactly one thing

Disconnect the test router’s internet uplink. Leave the router powered and keep the computers on their original Wi-Fi or Ethernet connections. Turning off the router would remove the network you intend to test.

Send a fresh line of text. Then send Run 15. Ask the operator to open the new attachment and reply with its contents. Write down the first point where the observed result departs from the expected one.

- **The chat still works, but no file opens.** Look for a pending transfer decision at the recipient. Check whether the source still has the file. A message confirming the offer can arrive before the file does.
- **The operator replies “blue stock.”** The previous attachment was opened. Both names were deliberately identical. Decide how the team will distinguish revisions in production.
- **The operator replies “white stock.”** You have evidence that the new document was available to the operator and that a reply made it back. Keep the uplink disconnected.

## Round three · Make discovery earn its place

Quit the app on both computers, reopen it and unlock the same accounts. Do not create replacement identities. Send a new challenge, such as the last four characters of a freshly chosen order number.

A successful restart shows that these installations could resume communication. They may still have remembered routes. To test whether a genuinely new participant can find the group, add a third computer with a new local account while the uplink is still disconnected. Have the original team verify the newcomer before sharing anything private.

If only the newcomer fails, inspect the fresh peer observations in **Connection → Peers**. Use **Announce now** and check both sides. A known pair succeeding while a new device stays invisible is a good reason to investigate discovery traffic before changing any account settings.

## A useful failure to arrange on purpose

If the test router offers an isolated guest network, move just the third computer onto it. Some guest networks permit internet access while preventing clients from talking to one another. Your router’s exact behavior is part of what you are testing.

Try the same challenge and move the computer back. A failure confined to the isolated network, followed by recovery on the original network, gives the person on call a concrete question to ask next time. Which network did the new arrival join?

| Observation | What it establishes | Still untested |
| --- | --- | --- |
| Run 14 opens | Baseline transfer works | Loss of internet |
| Run 15 opens with uplink out | Fresh bytes arrived | Restart and rediscovery |
| Both apps reopen and exchange a new challenge | Returning peers can communicate | First contact |
| A new device joins and replies | Fresh discovery and group exchange worked here | Another subnet |

## Leave the next shift a short record

A useful entry reads something like this. “Two wired computers exchanged Run 15 with the uplink disconnected. Both reopened successfully. A new Wi-Fi client could join on the staff network. We did not test the second building.” This is an example of a report, not a measurement of your site.

That last sentence matters. A working LAN in one building says very little about a second building whose route crosses the failed uplink. Repeat the exercise at each boundary the team actually relies on. Keep the [connection troubleshooting guide](https://octopusgarage.github.io/mesh-talk/help/diagnostics.html) available locally, along with the installers and a copy of the acceptance steps.
