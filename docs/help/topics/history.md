# Search and retain message history

Search available local conversations and choose how long this device keeps history.

## What opens at startup?

On an ordinary sign-in, Mesh-Talk reads a recent window of messages from encrypted local storage. Opening a conversation normally requests its latest 200 records. Sidebar search covers the latest 2,000 history entries in each eligible conversation. A message outside that search window can still be stored on this device. The app keeps message and reaction lists for up to 50 recently opened conversations, including the active one. Inactive lists share an estimated 8 MiB budget. When either limit is exceeded, the app evicts the least recently opened inactive lists first. Reopening one reads its history from disk again. Unread badges survive eviction. The 8 MiB figure covers inactive lists only.

The first sign-in after a storage upgrade can take longer while Mesh-Talk imports old records. After time offline, the conversation list may already be usable while missing messages are still arriving. The first time you open a conversation after a large import or sync, Mesh-Talk may need to update its local message index before it can show the latest page.

## Search available history

Use the sidebar search for messages across available conversations, or open the history control in a conversation header to search that conversation. Results reflect the locally available history and the app's visibility and expiry rules.

Sidebar search shows its recent-message window and tells you when more matches
exist. Selecting a result opens that exact message, including a bounded context
view when it is outside the current live history window. Use the return-to-latest
control to resume the live conversation. A message that has expired, been
recalled or become unavailable shows an explanation; matching text elsewhere
does not substitute for the selected message.

## Load older group messages

Open history in the group conversation header. The dialog shows up to 500 local
messages and requests a recent page from a peer. Choose **Load older messages**
when available to fetch the next page. If an earlier message is needed to fill a
gap, load the available older pages, then choose **Retry recent messages**.

If the peer is offline or the request is still preparing, choose **Retry history request** to try again. A reset starts the next request from the recent page.
Closing the dialog or switching conversations discards pending results from the
old view. In an account conversation this dialog reads the history already on this device. Linked-device sync can add eligible messages to that local history.

## Copy messages

Right-click a text message and choose **Copy** to copy the whole message.
To copy just a passage, highlight it first and right-click inside the selection.
You can also focus the message and press Shift+F10.

To copy several messages, choose **Select messages**, check the messages,
then choose **Copy** in the selection toolbar. Text and code are separated
by line breaks in conversation order, regardless of the order you checked them.
Copy is available only when every checked message is still loaded and has
visible, eligible text. Uncheck attachments or unavailable messages to continue.

## Flag a message for follow-up

On desktop, hover over a message and select the flag, or choose **Flag for
follow-up** from its menu. The flag fills in when the marker is saved.
You can flag messages in direct and group conversations. Temporary chats,
hidden or protected content and messages still being sent are excluded.

Select the flag beside search to open **Follow-ups**. Choose an entry to
see the original in context. Use **Jump to latest messages** to resume the
live conversation.
Opening a message or replying keeps the flag. Select its filled flag or the
circle in the list to mark it done. **Undo** is available briefly while
the original is accessible. Choose **Back** to return to your conversation list.
When you finish the last item, the conversation list returns automatically
and the flag beside search disappears.

Only you can see the list on this device. It holds up to 1,024 markers,
newest first. A flag saves the location alone. If you cannot access the
original, you can still remove the marker. For content you want to keep
independently of ordinary history, see [Favorites](favorites.md).

## Follow a reply

Replies show their quoted context beneath the main bubble, with the original
sender's name and an image thumbnail for photos. Filenames stay out of photo
quotes. The composer uses the same sender and preview while preparing a reply.

Select a quote, or focus it and press Enter, to center and briefly highlight the
original message. If the source is outside loaded history, the app opens its
exact local history context. Use **Jump to latest messages** to resume the live
conversation. A missing, recalled, expired or deleted source shows an explanation
instead of navigating to similar content. Requests are discarded after switching
conversations, owners or runtimes. Open the original photo to view it at full size.

Unavailable photos keep a placeholder until their bytes become available.
Protected, recalled and expired content stays concealed in quotes; oversized
images keep a photo placeholder without loading their bytes.

## Read delayed messages

Group messages can arrive after reconnecting through another authorized member or a post office. Their position follows retained conversation history rather than download time. While you read older content, the view keeps your place; use **New messages** or **Earlier messages received** to move to unread content.

Opening a conversation does not mark every offscreen message read. Newly recovered content can remain unread even when it was authored before messages you already read. Catch-up notifications summarize recovered messages rather than treating every row as a new live alert. If the app cannot open a tracked message or asks you to review more unread history, use the offered review or explicit mark-read action. See [Channels](channels.md) for recovery and sharing limits.

## How far back can messages arrive?

- **From a linked device:** With history sync enabled, a certified device can supply eligible history it still holds. Your devices can have different retention settings. See [Link devices](link-devices.md).
- **From an existing group member:** A reachable member that permits sharing can supply older retained messages and the keys needed to read them. Recovery can continue across multiple pages. See [Channels](channels.md).
- **When joining a group:** New invitation-based groups default to sharing up to ten messages from the three days before the invitation. The owner can change the policy for future invitations. Older channels without a signed policy share no invitation history.
- **From a post office:** A queued copy can survive for up to 30 days from its original arrival at a post office. Capacity pressure can remove it earlier. An authorized device may still have its own copy afterward. See [Post offices](post-offices.md).

## Find or clear an unread badge

Open **Unread messages** above **Received files** in the sidebar. The review
includes hidden conversations, conversations outside the current list and
messages waiting for their sender to be identified. Select a conversation to
open it, or use its checkmark to clear that source. **Refresh** checks for updated
sender information; **Mark all as read** clears the current unread indicators.
These actions keep your messages and allow later messages to become unread.

If the app badge could not be updated, the review shows a retry action while
automatic retries continue. A message missing from this device's history is not
proof that every device has lost it.

## Delete a chat or its history

When leaving a group, choose whether to also delete its history and remove the
chat from your linked devices. The option starts unchecked. If the group leave
is still waiting or fails, the history is not deleted. After the account leaves,
**Cleaning up history** can remain visible until cleanup is confirmed. The app
continues checking the original request; leaving the group and completing history
cleanup are separate steps. Closing the dialog does not cancel an account action
that has already been accepted.

If you kept the history, open the exited group's **Delete chat** action in its
chat footer or sidebar menu later. Confirming permanently removes that chat and
its history from your linked devices. This does not dissolve the group or remove
other members' copies. Favorites and files you exported are kept.

Linked devices apply the account change when they next synchronize. An offline
or outdated client may still show old data until it reconnects or is updated.
The completion shown here confirms this device's cleanup, not an acknowledgment
from every offline linked device.

**Delete contact** removes a contact from your linked devices and offers the
same optional history deletion. A contact can be removed while online. Removal
does not block them: a new incoming message or explicitly reopening the contact
can make the chat visible again. Deleted history stays deleted; ordinary
presence updates do not restore the contact.

### What happens when an old copy returns?

After you delete an individual message locally, this device keeps a small record of the conversation and message ID on disk. It uses that record to skip a matching old copy. Deleting the same message again reuses the record. Deleting many different messages can therefore leave growing metadata even after their bodies are gone.

For example, if you delete a message on your laptop while your phone is offline, the laptop recognizes the old copy when the phone reconnects. Restoring a backup made before the deletion can change that outcome because the backup predates the decision. Current backups preserve known local deletion records. See [Backup](backup.md).

## Keep an unfinished message

Text drafts stay with their conversation when you switch between contacts, groups
and personal notes. Other conversations show a red **[Draft]** label and preview;
opening the conversation restores the original text, including line breaks.

Drafts are encrypted on this device and restore after restarting and signing in
as the same local user. Saving happens after ten seconds without typing; continued typing restarts
the idle timer. Switching conversations or leaving the
window also requests a save. Quitting abruptly can lose recent edits. Drafts synchronize with certified linked devices when history sync is enabled.
Pasted files stay in their original chat when you switch conversations during
the same session. Across chats you can stage up to 64 files or 2 GiB by pasting.
Send or remove files to make room, or use **Attach**. Files, reply targets and
older rejected text copies are excluded from saved and synchronized drafts.
Camera and screenshot previews close when you leave the conversation.
If another device changes the same draft, automatic saving pauses for that
conversation. Switching chats or leaving the window keeps your unsaved text
in this session. **Save local versions** replaces the conflicting drafts with
your local versions. Other conversations continue saving normally.
Clearing or sending a draft publishes a deletion record so an older device
cannot restore it. Protected
drafts restore their protection mode with their text and show a concealed sidebar
preview. Protected text remains a draft until local durable acceptance; a rejected
send keeps both its text and protection mode for retry.
Sending or clearing the text removes its draft. A save error keeps your text in
the current window and offers **Retry**.

## Change retention

1. Open **More → Settings → History & backup**.
2. Choose **Forever**, 1, 7, 30 or 90 days, or **Custom**. For a custom window, enter a positive whole number, choose seconds, minutes, hours or days and save.
3. Before shortening retention, read the confirmation: eligible history is deleted immediately.
4. Choose **Create a backup first** if you want to preserve a recoverable copy before changing it.

Time starts at the message timestamp, including for messages received late.
Messages disappear from local history and search when their time runs out.
The app removes expired data in periodic batches. Stored data can remain until
cleanup runs, especially while the app is closed. This is not secure erasure.

Cancel keeps the previous retention value. Increasing retention later cannot restore deleted history. Other devices keep their own retained data; changing this setting does not guarantee remote deletion.

The storage figure on this page counts files directly inside the current profile folder, including history and indexes. Attachment subfolders and backups saved elsewhere are excluded. Open the page or choose **Refresh** to update it. At 1 GiB the page suggests reviewing retention or making a backup. This prompt does not trigger automatic cleanup. Deleting messages may leave the database file size unchanged.

Local retention and per-message expiry are separate. See [Delivery](delivery.md) and [Backup](backup.md).

## Further reference

[Retention and backup settings](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/settings.md#retention-and-backup)
