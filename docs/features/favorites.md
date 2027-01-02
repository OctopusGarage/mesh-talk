# Message Favorites

Favorites is an account-owned collection of useful messages and personal notes.
It is separate from **Message Yourself**, the self-account conversation, and from
contact pins/aliases. [User instructions](../help/topics/favorites.md) explain the UI.

## Saved forum posts

**Saved posts** opens the account's private post collection from Favorites or
the nearby board. Each entry follows an author account and stable post ID.
The post storage owner atomically retains verified versions and their media.
A withdrawal keeps the last complete private copy. Removing an entry releases
its retained media when the final reference disappears. See the [forum
exchange contract](../architecture/communication-channels.md#nearby-posts).

## Collection and metadata

Opening a visible collection or clearing the search starts the initial page
without a debounce. Nonempty search input coalesces for 200 ms. The current
account's matching rows remain visible during reload. A different query hides
those rows immediately. The list, storage, saved posts and detail views share
one responsive dialog frame. Scrolling stays inside the active view.

The message menu offers **Add to Favorites** and **Select messages**. Select up
to 100 accepted messages from one direct or group conversation and collect them
as one item. The core resolves exact canonical message IDs and stores their
snapshots in original conversation order; UI text is never source authority.
Pending, failed, recalled, unavailable, explicitly expired and protected sources
are rejected. Protected text and images cannot be collected or viewed through
Favorites; see [protected-message privacy controls](privacy-controls.md#protected-messages).
A multi-message save is atomic: it never silently omits a selected source.

Each item has an optional title (200 Unicode scalar values), overall description
(4,000) and a note for each message (1,000). Those fields can be edited later and
are searched along with content, sender/conversation labels and filenames.
Original saved content is read-only. Labels are presentation context, not verified
identity claims. Search queries are bounded to 200 characters; pages contain at
most 100 items and have an aggregate byte budget. The UI requests 20 at a time.
Each stored snapshot is bounded to 256 KiB. Oversized content is rejected rather
than truncated. Repeating the same exact selection reuses the existing item and
preserves its metadata; overlapping selections can capture distinct context.

## Lifetime and files

The core owns an encrypted account-specific journal independent of ordinary chat
history. Clearing or pruning source history does not delete a favorite. Removing
a favorite does not alter its source messages. Explicit message expiry still
withholds that member's content and file access; other messages and personal notes
remain. `View original` uses the exact namespace, conversation and message ID;
unavailable originals never fall back to matching text or timestamps.

Saving the message and retaining its file are separate outcomes. The receipt
lists each attachment individually. Missing content keeps a card without
granting transfer consent. Local read, verification, quota and write errors fail
the attempted copy. Retry reads authorized local data. Import accepts a regular
file only when its size and SHA-256 match the original manifest or the encrypted
local binding retained at capture. Older cards without trusted checksums cannot
authorize imports by filename. Protected or explicitly expired members remain
ineligible. Removing the final live reference allows reclamation.

The ordinary transfer limit (64 GiB) applies to retention. The 64 MiB in-memory
limit still applies to preview. The Core streams through the existing authenticated
media writer, verifies the staged ciphertext, rechecks the source and desktop
authorization and publishes before journal success. A cancelled or rejected
selection cannot expose a partial entry. Normal availability checks validate the
header and length. Explicit integrity checks, reading, export, migration and backup authenticate contents.

The account profile owns the journal, keys, encrypted bindings, capacity setting
and volume selection. Only ciphertext moves into a private directory on the
selected volume. Migration checks its marker, authenticates every copied file,
then validates the inventory revision and source and destination stamps before
committing the pointer. Old payload cleanup is best effort after publication.
An offline or replaced volume must not trigger a new store or locator deletion.
Keep the original profile and the selected disk together. A moved directory
alone cannot restore an account. A crash can leave unpublished encrypted files.

The optional budget counts logical bytes once per retained file ID. Lowering it
never evicts files. The owner checks available disk space separately. An
account-local index of up to 4,096 recent digests can reuse verified immutable
ciphertext via hard links within the managed store. Encrypted bindings retain
the original authentication context. Independent writes remain valid when
linking is unavailable. No links point to a user's downloaded file. Logical
usage can differ from physical disk allocation.

Attachment discovery filters live, missing, size-bounded file candidates before
canonical source protection checks. Unrelated metadata lookups and empty queues
must not materialize history. Actual candidates retain current protection and
final expiry/availability checks; a candidate hint never grants file access.

## Backup and recovery

Manual local-file and Google Drive backups include Favorites, titles,
descriptions, message notes and independently retained attachment bytes, even
after source history has been cleared. Both destinations use the same encrypted
recovery archive; Google sign-in does not replace its separate recovery key.

The archive carries logical collection records, including durable removal
tombstones. Restore retains the account identity, generates a fresh device, and
re-encrypts the collection and retained files under the new local password.
Expired message content and file access stay unavailable, and removal records
continue to reject stale edits within the same generation. Retained files remain
subject to live references and the 8 GiB total archive limit. Missing bytes stay
card-only and are counted separately in the preview. The storage view only reports coverage from a successfully recorded local or Drive backup. Older receipts have unknown coverage. The archive may subsequently have been deleted. Restore also supports
the early schema-4 Favorites format. Archives created before Favorites support
contain no collection records. See [snapshot compatibility](backup-recovery.md#snapshot-compatibility).

## Synchronization

Certified devices on the same account exchange a separately versioned, optional
Favorites request through the existing account-sync owner. Existing V1/V2 history
frame tags/encodings are preserved. Unknown optional requests on older devices
cannot substitute for successful Favorites sync or break supported history sync.
Pages are bounded to eight records, with 16 KiB chunks and a 256 KiB record limit.
Whole-exchange deadlines reuse the existing history/file budgets; per-chunk
timeouts do not replace them. Unchanged journals use a digest response, and file
transfers run separately through the existing bounded fair attachment workers.

Exclude a known protected source on both send and receive. If the protection
check fails, abort the page without accepting its digest or importing a
partial page. The next eligible history comparison can retry the same
unchanged journal. The failed check schedules no extra poll.

A sender can announce a locally authenticated checksum immediately. Files
without that binding require a complete authenticated read before the first
frame. Only the first frame gets an additional startup allowance of one second
per 512 KiB (up to 120 seconds) plus one second per full 16 MiB. Both peers
verify the streamed bytes before completion. A successful verified pull records
the source device for this session only. This count is a lower bound on observed
sources and cannot establish current availability or backup coverage.

Both devices must allow **Message history** to exchange collection content,
including title, description, message notes and removal records. Both must also
allow **Attachments** to exchange retained file bytes. Disabling synchronization
preserves the local collection. Offline edits reconcile when a permitted,
compatible source becomes reachable; there is no vendor-operated archive.

Whole metadata records use a deterministic revision/device ordering. Editors
validate both revision and device identity. Removal wins offline metadata edits
within one collection generation; only an explicit later re-save creates the next
generation. Durable removal tombstones prevent an older offline copy
from resurrecting a removed favorite. Only an explicit later re-save supersedes a
removal. Tombstones remain until a separately validated reclamation policy exists.

## Ownership and acceptance

`core/node/favorites.rs` owns canonical capture, encrypted persistence, queries,
retained-file authorization and metadata transitions. Its recovery adapter owns
logical collection encoding and validation; `core/node/recovery.rs` and
`core/recovery/snapshot.rs` own archive streaming, validation and staged install.
`core/node/account_sync/favorites.rs`
owns its optional sibling exchange. Here `core/` abbreviates
`crates/mesh-talk-core/src/`. Desktop `src-tauri/src/message_favorites.rs` adapts
commands under exact runtime/session admission through durable IO and plaintext
observation. Frontend typed IPC and `store/messageFavorites.ts` own reactive
queries; `features/chat/favorites/` owns selection, editing and browsing.
Selections and drafts retire on conversation/session replacement; late search or
mutation completions cannot disclose another owner's state.
Favorite-membership observations refresh for same-owner document or legacy broad
invalidations, while known pure sync-status changes leave the saved-membership
query quiet. Retired owner/runtime callbacks remain ineligible; status observation
must not substitute for document or mutation ownership.

Open views refresh on relevant document/file changes and foreground activation,
with five-minute repair. Hidden and minimized collection dialogs defer list
reads until foreground reconciliation. Each refresh page and queued follow-up
rechecks the view lifetime before starting more native work. Clocks wait for actual expiry or local midnight; a
monotonic floor prevents expired content returning after a wall-clock rollback.
After a local save, edit or removal, the favorites store owns the list refresh.
It tags the document notification so the open list skips its own echo while
membership and other document observers still receive it. An independent change
during the list read retains a follow-up.
Same-owner/query refreshes coalesce until the actual native read retires, even
after its UI watchdog. Retired owners and replaced queries cannot publish or
restart a stale refresh; independent foreground search retains its admission.

Focused journal and loopback tests establish persistence, atomicity, stale edits,
replay, policy intersections and unrelated-account rejection. Registered IPC tests
cover queued session replacement and app lock. Browser scenarios cover collection,
notes, search/edit/remove, exact navigation, keyboard and narrow windows. These
checks complement each other: mocked browser IPC does not certify native webviews
or real cross-machine sync. Owning `validation.json` files select these checks.
