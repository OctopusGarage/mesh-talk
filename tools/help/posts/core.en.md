# Where the desktop ends and messaging begins

A laptop with a conversation window and a small computer holding encrypted mail have something in common. Both need to recognize peers and exchange events. Only one needs a window.

## Follow a send

When you press Send, the desktop hands a command to the host. The messaging core owns the identity, network connection and event log. The interface can display the local result before a recipient confirms anything.

On a LAN, signed announcements help devices find each other. The next question is who owns the device. Comparing safety numbers over a separate trusted channel lets people check that association themselves.

## Two different lifetimes

An encrypted transport session protects a live connection. A message may need protection long after that connection closes. Direct conversations advance their keys as they exchange messages. Group conversations use separate sender keys.

This distinction lets a headless post office keep encrypted events for later pickup without joining the conversation. A relay can still observe addresses, timing and traffic volume.

## Test each boundary

A core test can disconnect a sender, reconnect a recipient and inspect the events that arrive. A desktop test can then ask whether someone looking at a file card can tell that the download is still pending. A successful event exchange alone cannot answer that second question.
