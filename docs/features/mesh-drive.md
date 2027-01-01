# Mesh Drive

Mesh Drive is in preview. Opening it does not grant anyone access to your files.

## Personal files

Open **My drive** from the chat sidebar. Import copies a regular file or a folder of up to 256 entries and 32 levels into the
current device's account profile. Keep an independent backup. The regular chat recovery archive excludes these files. Use a separate drive backup. Removing a chat or clearing
WebView storage does not change the collection. **Export to device** needs a new
destination. Existing files are never overwritten. Empty folders before
trashing them, including items pending permanent removal. Restore can fail if
the original name is taken.

The Rust node owns the SQLCipher catalog, grants and revisions. Immutable
objects use independent random keys, encrypted 256 KiB blocks and a digest
in the catalog. A save verifies length, every block and the entire digest
before publishing. Use **Save to My drive** on an available ordinary chat file to import a
separate copy. Protected, expiring, recalled and incomplete files are excluded.
Folder import rejects symlinks and special files and publishes all entries in
one transaction. Each device catalog holds up to 16,384 entries per account.
The local file limit is 64 GiB. Keep at least 64 MiB of
free space in addition to file storage. The drive initializes on demand,
uses at most two desktop workers and reads pages of 100 entries. There is
no periodic indexing task. Searches cover names across folders.

## Selective device sync

On the source device, share selected files with **My linked devices** for
a chosen duration. On the receiving device, open the source under **Shared
with me** and choose **Sync this page**. Both devices must be online and
hold a verified certificate for the other device on this account. Neither
contacts nor group memberships enable this feed. The publisher rechecks
the grant and certificate before each block. This is opt-in file transfer
separate from chat history and attachment sync.

A page copies at most 20 files, one at a time, into the receiver's root.
Each completed import and its source receipt commit together. A retry skips
completed items, including items moved to trash. Permanent removal clears
the receipt. A conflict stops the page without overwriting local files.
Rename conflicting entries and retry. Local edits, deletion and revocation
do not propagate to independent copies. Share a replacement explicitly.

## Encrypted backup and recovery

In **Backup & recovery**, select **Back up drive**. Store the generated key
separately before choosing a new `.mtdrive` file. The application does not
retain the displayed key. Anyone with both the key and backup can recover
the contents, including on a new device. Losing the key makes that backup
unusable. Each backup generates its own independent key.

The snapshot includes current personal files and their directory structure.
Trash, versions, grants, group files and office receipts are excluded.
The encrypted manifest authenticates each file key, length and digest.
**Restore drive** verifies all encrypted blocks before publishing the tree
with new local IDs. Existing files are preserved. A root name collision
aborts the entire import. Use an empty space or rename conflicting items.
The format is separate from account backups. A drive backup cannot log in
or restore chat history. The manifest limit is 16 MiB.

## Version history

Choose **Version history** on a personal file to upload replacement bytes
under its current name. The previous body stays encrypted on this device.
Restore verifies every block and the digest before swapping the current and
historical objects. Neither action carries grants to the new head. Release
office copies before replacing or restoring. Existing recipient downloads
and separately published group copies remain independent.

The catalog holds up to 32 previous versions per file and 4,096 per account
on this device. Delete versions explicitly when the limit is reached.
Trashing retains history. Permanent deletion queues every retained body for
reclamation. The personal byte count includes trash and historical bodies.

## Network resources

Open **Network resources** in My drive to ask discovered devices for files
you can read. Each contacted device can observe the request. Only discovered
sources participate automatically. Use the device picker for a manually
pinned server or to browse one source directly. Select the source below a
file to open that device, including its group filters or linked-device sync.

Results appear as each device replies. Type to filter loaded rows. Press Enter
or choose **Search next 20 pages across devices** to check unseen pages,
including additional pages on the same device. Repeat while sources remain.
Search terms stay local. Refresh restarts discovery. Failed pages can be
retried separately. A device can grant access in several ways at once.
Older peers may omit the access type and digest. Their rows stay separate.

Authorized listings can include a SHA-256 digest and an access mask. Bits
1, 2, 4 and 8 represent direct, LAN, reachable and group access. Bit 16
identifies an enrolled office publication. These describe the current
reader's matching grants only. They grant no access themselves.

Each source shows the account avatar and a device suffix. An office uses
its device icon. A disconnected or reassigned device loses its displayed
rows and pending reads. The source count includes eligible devices in the
scan even when a device returns no files or its listing fails. An authenticated
device with Drive or sharing disabled answers a list request with the exact
MTDR1 payload `{"sharing":false}` instead of an entry array. The reply
contains no file metadata and does not distinguish a pause from a disabled
feature. Downloads and links remain unavailable. Discovery carries no new
fields. Older readers reject the non-array reply. A disconnect from an older
publisher remains an unknown failure.

Exclude confirmed pauses from results, counts and retries. Discard any
previous pages from that source. Show the disabled state when browsing it
directly or when no active sources remain. Refresh checks the switch again.
Only a completed scan without failures can establish an empty result. A timeout or a busy local
Drive has its own retry hint. Other failures do not disclose remote policy.

While the view is active, a failed or interrupted first page gets one fresh
read when the same device and account reconnect, up to 20 such recoveries per
visit. Pending native reads must finish first. Refresh to include new devices
or check again after that budget is spent.

Matching digest and size group visible copies while preserving each name
and source. Downloads and independent saves can try up to eight matching
sources within one five-minute deadline. Each source checks its own grant
and revision. The advertised digest must match the transfer header and the
completed bytes. A retry starts over. Linked-device sync receipts and group
hosting stay bound to the selected source.

For offline access, keep a personal copy in advance or expand **Keep a copy
for this group** on a group publication and confirm the named group. This
creates a separate publication. When the original device is offline, other
readers can still download from a reachable authorized host. A private grant
alone creates no replica. Vault ciphertext is never a public download source.

A visit requests one page per source, up to 20 requests in sequence. Load
more continues unvisited devices before additional pages. The view keeps
at most 2,000 file rows in memory and labels the next batch when it will
replace that window. At capacity, queue a failed page for the next batch
without clearing the current results. Switching to Chat parks the queue.
Returning rechecks previously displayed source pages before making those
files actionable, with the same request limit. Back closes the network view
and returns to the previous library location. An already admitted
read may finish. No resource list is persisted or polled while idle.

## Sharing

**Send to chat** queues an ordinary independent encrypted chat attachment.
It follows [attachment delivery](../architecture/attachment-transfer.md) and cannot be
withdrawn by changing drive permissions. **Grant online access** lets the owner choose one account, a current group,
any discoverable reader on the physical LAN, or readers on all permitted reachable networks.
Choose 1, 7, 30, 90 or 365 days (default 7), or **Until revoked**. A new public scope
replaces the previous public scope for that file. Other grants remain independent.
In **Network shares**, choose an online device to request a page of files. The
device can appear before it has shared any files. Discovery advertises devices;
file names and content are requested over the authenticated drive connection.
A routed discovery observation alone cannot satisfy a physical-LAN grant.
Search by contact or group name when sending a copy. Confirm the selected conversation before sending. After granting access, the file opens directly in **Sharing details**.
**My shares** lists active grants across folders. Consumed single-use links
remain visible in sharing history until expiry, but do not count as active
access. Public grants appear first, followed by other active grants, then
consumed links and storage receipts. Select a file to open
**Sharing details** to revoke individual grants. Access without an expiry
still requires the publishing device to be reachable and unlocked.
On a contact device, select a group to restrict the list to that group's grants.
**Save to My drive** imports an independent copy into your root folder.
A conflicting name leaves the existing item intact. A save from a share,
a chat import and sending a copy can stage plaintext in a private temporary
directory. A crash can leave temporary files behind.
Open **Sharing details** to inspect readers, expiry dates and storage
receipts. Revoke one grant or revoke all access to end future reads. A reader
who also belongs to an authorized group retains that separate grant. Moving a file to trash removes grants.
A downloaded copy remains under the recipient's control.

The MTDR1 request prefix selects a direct authenticated session. Listing
returns up to 20 files and continuation evidence. Each read uses the exact
file ID and revision. Group access follows the serving device's accepted
membership state. A partition can delay removal. An in-flight block can
finish before the next authorization check. An active source has two serving
slots. Lists time out after ten seconds and downloads after five minutes.
Interrupted direct downloads must be restarted.

## Group files

In **Group files**, select a current account group and publish a regular
file. Each participating host owns a separate encrypted copy for the group.
Choose **Group catalog** for the selected group to browse this device's
retained copies alongside group publications and files explicitly shared
with the group by reachable members. Search loaded names and sources or
filter by device and file type. Files with the same digest and size share
one row, with a name and source for every copy. Matching names alone remain
separate. Export uses the displayed local copy when available. Select an
individual source to browse just that host. **Save to My drive** uses a
remote source to make a private copy.

The catalog uses the [network resource limits](#network-resources).
Refresh to include newly reachable members. A failed listing can be retried
without discarding other results. Offline files have no persistent directory
entry on this device unless you kept your own copy. You can also choose one
online contributor in **Network shares** and filter by group.

**Keep a copy for this group** downloads and verifies a separate encrypted
copy. For a group publication, the device registers as a host with the
device that supplied the bytes and, when different, the original publishing
device. Both learn which device kept the file. The publisher also learns
which host supplied it. For example, if B supplied C with A's file, A can
contact C even after B disconnects or deletes its local copy. Until both
registrations succeed, a new copy stays local and outside the group catalog.
Registration requires compatible clients with Drive sharing enabled. After registration,
members can download the copy while the original source is offline. Keeping a
file from a personal group grant creates a separate publication once the
source confirms the grant.

A host checks current accepted membership for both ends. An invitation alone
grants no access. New members can read retained files. Group files have no
personal expiry or inherited grants.

- **Delete local copy** permanently removes this device's publication. Other
  devices keep their copies. This also ends this device's role in forwarding
  future withdrawals for this file. Local deletion still works after leaving.
- **Withdraw from group** is available to the member who published the file,
  on that device, while still a member. It removes this copy immediately and
  queues requests to registered devices. A linked host removes the matching
  group copy automatically and queues requests to its own registered hosts.
  To keep a private copy, use **Save to My drive** or **Export to device**
  before withdrawal.
- **Refresh status** reloads the local inventory. **Withdrawal receipts**
  counts confirmed and outstanding device requests for the selected scope.
  It shows up to 100 details, unconfirmed first, by file and device ID suffix.
  C ← B means C registered through B. Registration records past participation.
  A receipt confirms removal from the replying device's group catalog only.
  It cannot certify physical erasure or deletion on other hosts.

When a device learns of a withdrawal, its catalog excludes matching copies
advertised with that publication ID, including search and fallback sources.
Other publications of identical bytes stay available. A device that has
never learned of the withdrawal can still see a stale source.

An offline device can continue sharing until the notice reaches it. Pending
work survives restart and retries when the route returns. An online failure
retries after two seconds, doubling up to one minute. Paused sharing, changed
membership or an old client can prevent delivery. Older direct registrations
need their source online once to learn the original publisher. Copies made
before registration support have no source link. Independent publications, exports and
private saves are outside withdrawal, even when names and contents match.

Each account can host up to 4,096 files per device. Names are unique per
group on each host. The combined feed checks up to 128 group scopes.
Select a specific group to query it independently. Each publication accepts
up to 128 registered devices, within 8,192 device records and 8,192 withdrawal
records per local account. A new withdrawal reclaims settled records older
than 90 days. Outstanding notices are retained. A full history rejects a new
withdrawal without deleting the local copy.

## Post office library

The headless node accepts an optional `--drive-config /absolute/library.json`
in post-office mode. Only enrolled **device IDs** may read the listed files.
The operator controls the original plaintext. Publish only material intended
for those readers. Replace the configuration and restart to change access.
A reader selects the office in the same source menu as personal shares.

```json
{
  "readers": ["0123456789abcdef0123456789abcdef"],
  "files": [
    {
      "path": "/srv/public/example.txt",
      "size": 3,
      "sha256": "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    }
  ]
}
```

The example file contains exactly the three bytes `abc`. Use an absolute
regular file path and the SHA-256 of its original contents. The server stages
and verifies a snapshot before releasing bytes. The office checks for twice the selected size plus 64 MiB of free temporary disk space before staging. Configuration is limited to 256 KiB, 1024
readers and 512 distinct contents. No mailbox expiration, federation or
automatic directory traversal applies. Use [Group files](#group-files) for a retained member-hosted copy.

## Encrypted office copies

To allow enrolled devices to retain ciphertext, add a `vault` to the same
configuration. Use an existing dedicated directory writable only by the
office process. The example allows 10 GiB per device with a 1 GiB free-space
reserve. Account for the number of readers when provisioning the volume.

```json
{
  "readers": ["0123456789abcdef0123456789abcdef"],
  "files": [],
  "vault": {
    "root": "/srv/mesh-drive",
    "bytes_per_device": 10737418240,
    "reserve_bytes": 1073741824
  }
}
```

Select a file and choose **Store encrypted copy** for each desired office.
A confirmed count records past acceptance after ciphertext verification and
sync. Use **Repair local file** to replace a missing or damaged body after
verifying the original digest. Only the original device can claim these office receipts. The independent drive backup contains the keys and bodies of current files. The office observes the device, opaque ID, size and access times.
It does not serve these copies to other members. Removing an office share
from the configuration prevents reads but leaves its data on disk. Use
**Delete office copy** before retiring an office or purging the local item.
If the office is permanently unreachable, open **Sharing details** on
the trashed file and confirm **Forget receipt** twice to allow local deletion.
This leaves the remote ciphertext on disk and cannot recover a lost key.
The operator is responsible for any inaccessible or abandoned storage.
Vault operations are serialized. Transfers have an absolute five-minute
deadline. Retry **Store encrypted copy** on the same node to resume
an interrupted upload. The node retains an unpublished encrypted prefix.
The sender verifies local data again and sends only the missing suffix.
A full ciphertext digest mismatch discards the partial file and preserves
any previous complete copy. Partial files consume the device quota.
Releasing a copy clears its partial upload too. Upload admission reclaims
partial files untouched for 24 hours for that device. If confirmation was
lost after publication, retry or explicitly release the copy. Reserve enough space for a second copy on retry.

## Standalone storage

Run `mesh-talk-node --drive-only /srv/config.json --name storage --port 47481 --keystore /srv/profile/device.keystore --password-file /srv/password` with
a dedicated profile, a private password file and the library configuration above.
Give each service exclusive use of its vault directory. The service opens a
TCP listener without discovery, federation, a mailbox or a chat account.
It admits up to eight handshakes/sessions, with ten seconds for authentication
and the first request. Two library operations may run at once. Different
devices may upload concurrently. Each device has one exclusive vault operation
so its cleanup and quota scan cannot race a read, write or release. The service
counts outstanding suffixes against free space until each transfer ends.
A transfer in progress can therefore cause a conservative space refusal.

Up to six uploads wait in FIFO order for a library slot for at most 500 ms.
An enrolled uploader may receive `MTDR1-busy` before any data is accepted.
Older clients reject this non-offset reply. New clients retry at most three
times after 100, 300 and 900 ms plus up to 99 ms of jitter, within the original
five-minute deadline. They recheck permission and the object revision on retry.
A quota refusal, disconnect or missing receipt never triggers this retry.
To exercise concurrent uploads, run
`cargo test -p mesh-talk-core --lib bounded_vault_pressure -- --ignored --nocapture`.
The public key and bound port appear on standard output.

Verify the full 128-hex-character public key with the operator. In **Storage
nodes** enter that key followed by `@192.0.2.1:47481` using the actual endpoint.
The local encrypted database holds up to sixteen pins per account. Updating
the address preserves the device identity. Release its copies before removal.
Only explicit Drive operations dial the endpoint. Existing privacy and relay
policy must allow it. Disabling post offices also disables standalone access.

## Resumable repair

Choose **Resume from replicas** on a personal file to retrieve ciphertext
in groups of eight authenticated frames. Up to sixteen receipt holders are
tried in rotation. Each holder gets at most one request per
segment. A connection or protocol failure retires that holder for the repair.
A holder with a corrupt segment can still supply a different segment once
another holder supplies valid bytes for the current one. If every holder
fails at the same offset, the repair stops with only the verified prefix.
Each received frame is decrypted and hashed once per attempt. A failed
segment discards all its digest updates before trying another holder. The
checkpoint lives only in memory. Complete frames are read directly from the
segment and only a split frame needs a separate buffer.
With at least two available holders and two remaining segments, repair can
fetch adjacent segments from separate holders concurrently. At most two
segment bodies (4,194,752 ciphertext bytes total) are in memory at once.
The later response waits in memory during earlier retries. Only contiguous
authenticated bytes reach the partial file. A single holder or final segment
uses one request at a time. Cancellation drops both pending reads and any
uncommitted response. No additional work runs while idle.

After two concurrent full segments pass verification, the client compares
their request durations. If one took at least three times as long and at
least 250 ms longer, the client holds that node in reserve for the next two
verified segments. It can return sooner if all active holders fail at an
offset. Only one node can be in reserve. With two holders this temporarily
reduces concurrency to one. No timing history survives the repair.

Each request expires after thirty seconds. Older offices
without range support still work with single-office repair.

One resumable repair runs at a time. An interruption leaves a partial
encrypted file beside the object. A retry authenticates the saved prefix
and discards a torn or invalid tail. The ordered full digest must match
before atomic replacement. A mismatched digest clears the partial download.
Permanent deletion reclaims both files. Reserve space for a second encrypted
body and the 64 MiB free-space floor.

## Automatic placement

Automatic placement is off by default for each file.

After registering at least two standalone storage nodes, select a personal
file and choose **Keep 2 copies on registered nodes**. This authorizes
placement on the current set of registered devices. Later additions do not
become eligible until you turn the option off and on. The encrypted catalog
holds up to 128 policies. The counter measures receipts on eligible devices,
without probing the present health of previously accepted replicas.

Opening the containing page, including after enabling protection, attempts
placement for up to four incomplete files. Files without a recent attempt
go first, with page order breaking ties. The sidebar remembers up to 128
attempts in memory during the current session. This lets later files make
progress even when earlier files repeatedly fail. One upload runs at a
time, skipping existing receipts and trying the next registered device
after a failure. You can browse during placement. Leaving the page retires
its remaining jobs once the current file finishes. Only the most recent
waiting page can start new uploads. Retry by revisiting the page.
There is no idle worker.
Stop automatic copies before releasing a protected replica. Stopping,
trashing or replacing a file cancels future scheduling and leaves previously
stored ciphertext in place. Release replicas separately before replacement.

## Temporary links

Select a personal file and choose **Temporary link**. Select a recipient
account or allow any authenticated Mesh Talk peer who holds the link.
Filtering keeps the selected account. Granting access to anyone with the
link requires an explicit selection. **Copy link** checks the exact grant
again and hides the URL if the check fails or the link is no longer usable.
Links expire after one hour, one day or seven days. The default single-use
setting consumes access when the publisher accepts the request. A failed
or interrupted download requires another link. Clear the checkbox for
repeat downloads until expiry. Select and copy the displayed URL before
leaving. Send it privately. Paste it into **Open link** on a device that
can reach the publisher, then choose a new destination. These are
application links. They require no public HTTP server and do not work
as browser downloads. The publishing device must be online and visible
under its existing network policy.

The fragment carries a random 256-bit secret. The encrypted catalog stores
its digest, scope and expiry in the existing grant budget. Links never
appear in discovery or a recipient's file list. A single-use claim commits
before transmission. The server checks the authenticated reader, current
grant, expiry and object revision before each block. **Sharing details**
shows link scope, use state and expiry. Revoke a link there, or use
**Revoke all access** on the file. Neither operation removes copies that
have already been saved.
