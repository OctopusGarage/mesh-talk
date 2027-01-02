# Linked-device synchronization design boundaries

For current user behavior, use [Message Yourself and linked devices](../features/settings.md#message-yourself-and-linked-devices).
[Architecture](../ARCHITECTURE.md) owns implemented account synchronization and
[network architecture](../network-design-reference.md) owns routes and resource
budgets. This document owns extension decisions; it is not an implementation
plan or a record of completed validation.

## Keep the existing replication owners

Personal messages/files and authorized group content reuse existing event,
account-history and encrypted media paths. Message Yourself is the account's own
conversation; it must not depend on another device being discoverable. Group
content requires accepted account membership and a verified device acting under
that account's current grant. Linked devices inherit their account's membership
and role; the group owner does not approve each device. Legacy device-only groups
require a compatible owner-authorized account-grant upgrade before this can be
established without the original owner's device online.

Keep synchronization selection in a shared core-owned decision function reused
by live sibling fan-out, import and history bootstrap. Do not duplicate category
checks in host adapters or UI components. Device-local preferences select data;
they do not establish cryptographic authority or revoke a device.

A central account service or replacement messaging stack would change the
project's local-first trust model. A general CRDT engine is justified only by an
actual concurrently editable document, not ordinary immutable message history.

## Account and device decision boundaries

| Concern            | Account decision                                                                      | Device responsibility                                                                    |
| ------------------ | ------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------- |
| Identity           | Login credentials, nickname, avatar and bio                                           | Local storage namespace, encrypted storage keys and active session                       |
| Contacts           | Contact account, remarks, pins and visibility                                         | Reachable routes and individual device certificates                                      |
| Groups             | Invitations, accepted membership, ownership, roles, removal and departure             | Signed event provenance, authenticated inheritance and independent sender keys           |
| Group presentation | One member and avatar per verified account; shared group directory                    | Presence evidence and availability of retained copies                                    |
| Messages           | Account conversation, own-message identity and authorized account actions             | Transport acknowledgements, original event signatures and verified attachment bytes      |
| Preferences        | Portable account preferences and private libraries under their synchronization policy | Download paths, OS permissions, autostart, saved-login permission and local-agent grants |
| Calls              | Ring the contact account                                                              | Authenticate the chosen answering device and bind its media session                      |

Every user-facing entry point must reuse the owning account rule, including group
creation. A selected device is only a route to authenticate the invited account;
matching names do not prove matching accounts. New desktop groups commit the
existing account-authority format at creation rather than waiting for a legacy
migration. The older creation primitive remains available for compatibility
fixtures and SDK consumers that explicitly use device-only groups.

Reference member snapshots may supply names, avatars and member counts without
manufacturing local membership or management rights. Missing or incomplete facts
remain unknown. Account-private sync selection does not turn group ownership
into a device permission, and an unavailable route does not revoke membership.

## Private-state replication

Portable contact remarks, pins/visibility and supported appearance choices use
account-bound preference records. Shared login credentials use a separate private
account-access record and encrypted local credential envelopes. Message Favorites
have their own bounded replay and tombstones. These owners must not be replaced
by another generic synchronization engine.

Read positions, drafts, custom group photos, installed sticker libraries and their
private-use choices use separate account-private records alongside messaging and
files. Maintain these contracts when extending their existing owners:

- Define an account-private, versioned record and its authenticated writer,
  conflict rule, tombstone and import limits. Do not put private state into a
  shared group event or infer public read receipts from a private read position.
- Keep hardware paths, download destinations, OS permissions and saved-login
  permission local. Shared account login credentials remain separate from each
  device's retained storage keys and active session. Portable appearance choices
  must tolerate missing packs.
- Preserve concurrent drafts or expose the conflict. A last-write-wins overwrite
  can silently destroy user input. Merge decisions should be pure and testable.
- Keep selection independent in each direction. Turning synchronization off
  stops future transfer; it cannot retract plaintext or records already copied.
- State attachment-byte availability independently of message metadata. Missing
  files need an honest visible state, authorized recovery and integrity checks.

### Desktop private notes

The notebook in the chat sidebar reads account documents on demand. Each
private_note v9 key names a random note ID and its source device. The source
must match the signed writer. The encrypted profile owns the content across
WebView resets. Clearing conversations or Favorites leaves notes intact.
Both certified devices must allow History. The existing document exchange
advertises nonempty note collections only with consent. Older readers skip
the new domain. Unlinking stops future exchange and cannot erase offline copies.

Authors can enable Require verification per note. The optional protected flag
travels with the signed payload. Its absence means ordinary access. The
desktop returns blank titles and bodies for protected versions in generic
reads. The list hides all conflicting heads of that note from search and
previews. One app-lock identity check opens only the selected note's exact
versions. Returning to the list, closing Notes or replacing the session drops
the editor's revealed versions. An interrupted protected draft requires a
new check bound to the same unfinished edit. Canceling recovery leaves that
edit available beside the ordinary list. Conflict resolution and new copies
retain protection if any current head required it. Removing protection is an
explicit action after opening the note. There is no persistent unlock token
or idle polling.

This is a viewing control within the desktop app. It adds no separate
encryption key, cannot retract earlier unprotected revisions, exported files
or shared copies, and takes effect on other devices after synchronization.
Older builds with strict payload readers can reject the new field.

Each device replaces only its own row using the expected document version.
The payload records the highest observed revision of each other writer for
that note. A revision remains visible until a later edit acknowledges it.
Concurrent heads remain separate until the user selects a version. Saving
another copy creates a new ID. A stale local save keeps the editor open.
Trash retains the text. Permanent deletion replaces the local branch with
an empty deletion marker that supersedes observed versions. Older branches
can remain in encrypted storage. Deletion provides no secure erasure guarantee.

The store admits 256 note and writer pairs including deletion markers, each
up to 64 KiB of JSON with at most 128 other writer revisions. These limits
bound retained payloads to 16 MiB before the shared storage budget. The list
loads metadata in pages of 64 and reads changed bodies serially. While open,
the list coalesces document invalidations. An unexpected revision from any
device blocks sharing and conflict resolution until the user reopens the
note. A failed refresh can be retried without discarding edits. Saving uses
the versions seen at open plus the editor's own acknowledged writes. A
700 ms quiet interval or explicit save commits an edit. Closing the dialog
releases the list cache. An interrupted, unsaved edit stays in renderer
memory under its local user, account and device until saved or discarded.
Reopening Notes in the same window offers it as a new note so a stale editor
cannot replace newer versions. Quitting or clearing the WebView loses this
uncommitted text. There is no independent background timer.
Imports use the same serialized UTF-8 size check as writes, including title,
metadata and JSON escaping. If an accepted file exceeds the record budget,
the editor keeps its text available for shortening or export before saving.
The list counts all stored note/writer records, including superseded
versions and deletion markers. The byte total uses their signed payload
lengths, not disk space. At 90% of the record or individual payload limit
the notebook warns the writer. A full collection can still replace a local
writer's existing record. A first edit on another device needs a new slot.
The editor measures the encoded write with the observed sibling clock.
An oversized draft remains editable and exportable without an autosave loop.

The unfiltered active list offers an unencrypted ZIP of saved Markdown
bodies. Only single, unprotected active heads qualify. Exclude every version
of an unresolved conflict, trash, deletion markers and unsaved drafts.
Confirm the count and recheck the account's metadata before downloading.
Cancel on a stale or failed read or a retired view. Use numbered filenames
so duplicate titles remain distinct. Export changes no sync state.

Markdown preview disables raw HTML, images and link navigation. Export writes
the body as plain Markdown. A shared snapshot is a normal account text
message with the title and body, subject to ordinary send limits and retention.
Recipients may copy it. Later edits and deletions do not propagate to them.

## Offline behavior and retention

A linked device can only obtain retained content from reachable authorized
sources. Local deletion, retention pruning, relay custody and account-wide
redaction are different operations. Tombstones and compaction need explicit
causal/retention rules; a local prune must not silently become remote deletion.

Use existing bounded history pages, authenticated sibling reconciliation and
encrypted persistence. An unavailable peer or expired mailbox cannot imply
complete history. Keep retry state, incomplete transfers and unresolved conflicts
visible without claiming a global synchronization percentage.

## Group authority and announcement convergence

Track membership and announcements as separate decisions. An invitation is a
pending membership state. The recipient must accept before current group
information can be released to it. Membership applies through admitted signed
controls, with account membership inherited by verified devices where the group
supports account grants. A signed control committed locally and the effective
state on another device are separate observations. An offline device learns
about a removal when it applies the relevant authenticated controls. Legacy
automatic acceptance rechecks the selected invitation and accepted sibling
against the current signed group projection at the membership commit boundary.
An ordinary invitation still requires the recipient's consent.

A linked-device archive authenticates the requester as a sibling and qualifies
the serving device against signed membership and the group sharing policy.
Retaining a sibling's plaintext copy creates no membership, group key or
delivery receipt. Public group event admission and current metadata access
use their respective group authorities. Keep archived readable history distinct
from authorization to obtain new group content.

Announcements are independently revisioned, owner-authorized group metadata.
A selected announcement still waiting for its current key or local projection
has pending availability. That state differs from a settled empty announcement
or a committed clear tombstone. When an authorized source becomes reachable,
recover the current revision through the existing bounded group metadata path.
The ability to obtain current information does not grant access to pre-join
history. Replaying earlier controls and metadata must not restore a superseded
grant or make a pending reinvitation effective.

For changes at this boundary, verify the linked-device reconnect fixture
against the original source event ID, then separately exercise group removal,
replay and reinvitation. The signed-event fixture checks projection and
authorization. The real TCP current-metadata fixture checks transfer from an
eligible holder after the owner exits.

For a repeatable loopback sample, run the continuation test by itself:

```sh
MESH_MEASURE_ACCOUNT_CATCH_UP=1 RUST_TEST_NOCAPTURE=1 make test-focused \
  TEST_PACKAGE=mesh-talk-core \
  TEST_FILTER=account_history_worker_drains_continuation_without_waiting_retry_interval
```

The fixture queues forty messages before starting the receiver. It reports
elapsed time through readable history, encrypted application-frame bytes sent
across both endpoints, and the longest gap between completed pages and the
next request. The counters are process-wide, so an isolated invocation is
required for attribution. The sample excludes fixture seeding, link-layer
overhead and physical-network variability. It does not establish a production
throughput or storage budget.

## Future account authority V2

Every currently linked device shares account authority. Removing a roster entry
or changing a selection preference cannot revoke a copied signing secret.
Identity-preserving revocation therefore needs a separately reviewed protocol,
not a settings toggle. Until then, suspected compromise requires the documented
new-identity/recovery boundary.

Authenticated exact-device transitions can repair a foreign contact's previous
account pin. They do not retire an existing grant in this node's own certified
sibling registry. A departing certified sibling therefore remains blocked until
a separate revocation protocol can durably retire its grant and reject stale
certificate imports. Never relax private account-export checks or alias account
roots to bypass this boundary.

An authority redesign must define distinct management and routine device keys,
versioned enrollment/revocation proofs, key rotation, authenticated device state,
recovery credentials and old-device compatibility. Keep root recovery material
separate from ordinary synchronization; do not make inaccessible devices a
mandatory quorum for recovery.

Offline devices learn revocation only after authenticated evidence reaches them.
Wall-clock claims cannot prove whether an old signed record predates compromise.
Define an accepted frontier and quarantine unaccepted revoked-author records.
Nothing retracts plaintext already copied to another device.

## Acceptance requirements for extensions

Use pure policy/conflict tests and temporary encrypted stores for local rules.
Use loopback devices for authentication, admission, selection and replay; include
restart, retry, malformed pages, denied import and sender exit before download.
Wire or authority changes need explicit version negotiation and old-device
rejection/fallback tests. Physical network and native desktop claims require
separate evidence under [platform validation](../development/platform-validation.md).
