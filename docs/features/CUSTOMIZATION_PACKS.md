# Customization packs

Mesh-Talk includes basic light, dark, and OLED themes and starts without optional packs. Avatar libraries, personal themes, and sticker libraries can be installed from the marketplace or a local ZIP file. The desktop saves private packs in the native profile for the signed-in local user and verified account. They remain available offline and when appearance sync is disabled. Removing an avatar library does not change avatars already selected for a profile or channel, because selected avatars are copied into the existing avatar store. Removing the active theme switches the app to dark. Removing a sticker pack removes its collection from the picker. New sticker messages retain their own encrypted media independently; older ID-only messages display their fallback text when their pack is absent. Previously sent cat stickers use their original IDs and resolve to Cat Stickers artwork when that pack is installed. Previously sent unprefixed Noto stickers resolve through Google Noto (or a still-installed Noto Favorites pack); removing both leaves their emoji fallback. Existing Noto Favorites installations remain until the user removes them.

## Desktop builds

`cd frontend && npm run build` makes the frontend without optional pack ZIPs or a separate Noto artwork directory. Tauri builds use the same behavior. The release workflow publishes one desktop package per platform and CPU architecture, with no edition flag or filename suffix. Upgrading preserves packs already installed on the device.

## Runtime loading

The renderer keeps an image-free library catalog. Startup prepares that catalog
and the selected theme; opening a gallery or sticker picker reads its selected
library. Compact conversation labels use catalog metadata. A visible legacy
sticker retains its selected artwork rather than the entire library. Closing or
replacing the view releases its payload; transient read failures offer retry and
must not persist a replacement theme.

Private archives, image-free catalog entries, marketplace origins, local edit
sequences, pending flags and linked versions commit in a single SQLite transaction.
A local deletion stores a tombstone with its sequence and releases the archive.
SQLite can reuse freed pages on subsequent installs. Each read or edit opens its
connection on demand and closes it on completion. Private tombstones hide bundled
entries. Bundled assets retain their public IndexedDB catalog.

After import, linked recovery selects pending IDs from a partial SQLite index
on the catalog's pending flag. The first lookup builds the index from existing
rows, including offline deletions. Edits and acknowledgements maintain it in
the same transaction. An empty sweep reads no pack catalog rows or archives.
Each selected ID is read again under the active scope before publication.
An incomplete import still reconciles the full catalog.

On upgrade, the desktop copies scoped IndexedDB rows one archive at a time.
Each import inserts only an absent ID. An interrupted import resumes on the next
load, preserving existing native edits and tombstones. A completion marker retires
the scoped browser source after all rows are durable. The point lookup for the
selected theme can import its own row before catalog migration completes.
Unscoped legacy libraries retain the explicit keep-source attribution policy.
Scope, content revision and request lifetime qualify completed payload reads;
identical reads share work and at most two full rows are admitted concurrently.
Queued distinct reads and shared-flight observers each have a limit of 64; excess
admission fails retryably. A retired queued reader starts no disk work unless
another current reader needs the same payload. Admitted work retains its slot
until actual settlement. Pending publication selects metadata first and reads one
archive at a time, so an offline backlog does not retain every pending payload.
During migration and in browser builds, only the active account and public library retain IndexedDB connections. Scope
replacement/logout, browser version changes and unexpected closure retire those
connections; already-admitted operations release their retired connection after
the last lease settles. Legacy reads stay ephemeral and failed opens remain
retryable. This bounds retained connections, not every in-flight browser request.
Equal linked versions use fresh compact metadata before read-write admission;
actual mutations recheck current scope, version and local edits in their atomic
transaction. Theme selection and remote catalog projection do not trigger local
publication; committed local edits retain their own invalidation.
There is no inactive full-pack cache. The selected theme and open library still
use a full legal pack in this stage: the 24 MiB extracted-content limit can expand
to roughly 32 MiB of base64 characters, with further string/runtime overhead.
This is not a global renderer-memory guarantee.

Optional native sticker sources are prepared sequentially from transient pack
reads. The registration coordinator retains small content tokens and completed
identities, not artwork URLs or archives. This preserves the existing native
128-entry/32 MiB cache and its exact content/proof checks; it does not guarantee
that every installed sticker remains cached. A durable demand-only native source
index is a separate capability. Wire pack and sticker formats are unchanged.

## Create a pack

Place `manifest.json` at the ZIP root and image files under `images/`. The ZIP must be at most 12 MiB, contain at most 256 entries, have at most 24 MiB of extracted content, and use images of at most 3 MiB each. Avatar and theme images must be PNG, JPEG, or WebP; sticker images may also be GIF. Animated WebP, APNG, and GIF stickers work in browsers that support those formats. SVG, CSS, JavaScript, remote image URLs, executables, and unrelated files are not accepted. `credits.json` is allowed for attribution. Names and IDs are plain text. Pack IDs must be 3–80 lowercase letters, digits, dots, underscores, or hyphens. Use a stable ID and increment `version` in `major.minor.patch` form when publishing an update; installing a pack with the same ID and library type replaces it. An avatar pack cannot replace a pack with the same ID in another avatar category.

Create a source folder with this layout (replace the example images with your own):

```text
my-pack/
├── manifest.json
└── images/
    ├── first.webp
    └── second.png
```

The `format` value is always `1`. `id` must be unique across all pack types; avoid the reserved IDs `light`, `dark`, and `oled`. `name` and each image label may be at most 80 characters. Every referenced image must be inside `images/`, with no `.` or `..` path segments. A ZIP may contain up to 100 avatars or stickers, or 60 theme wallpapers. A ZIP created on macOS should exclude `.DS_Store` and `__MACOSX/`.

An avatar library:

```json
{
  "format": 1,
  "id": "example.portraits",
  "version": "1.0.0",
  "name": "Portraits",
  "kind": "avatar",
  "category": "personal",
  "fit": "cover",
  "avatars": [{ "label": "Ada", "file": "images/ada.webp" }]
}
```

Set `category` to `group` for channel avatars. Set `fit` to `contain` for logos or artwork that should remain fully visible.

A theme:

```json
{
  "format": 1,
  "id": "example.forest",
  "version": "1.0.0",
  "name": "Forest",
  "kind": "theme",
  "base": "light",
  "colors": {
    "background": "44 34% 96%",
    "foreground": "160 22% 16%",
    "primary": "154 42% 31%"
  },
  "wallpaper": "images/forest.webp"
}
```

`base` may be `light` or `dark`. `colors` overrides the named design tokens from `frontend/src/lib/pack.ts`; each value is an HSL triplet without `hsl(...)`. A theme may also provide a `crest` image, or a `wallpapers` array of `{ "id", "title", "file" }` entries instead of one `wallpaper`. The app remembers the selected wallpaper separately for each installed theme and shows it in that theme's preview. Keep text and controls legible against your colors; the app does not automatically correct contrast.

Theme colors must use token names from the [shared format validator](https://github.com/OctopusGarage/marketplace/blob/main/src/lib/pack.ts) (for example `background`, `foreground`, `primary`, `card`, and `border`). At least one color is required. HSL hue must be 0–360; saturation and lightness must each be 0–100%. Wallpaper IDs must be unique within the pack and contain only lowercase letters, digits, and hyphens; wallpaper titles are at most 80 characters. A good workflow is to start with three colors, install the ZIP locally, and inspect both text and controls in the app before adding more overrides.

A sticker library:

```json
{
  "format": 1,
  "id": "example.reactions",
  "version": "1.0.0",
  "name": "Reactions",
  "kind": "sticker",
  "stickers": [
    {
      "id": "wave",
      "label": "Wave",
      "fallback": "👋",
      "file": "images/wave.webp"
    }
  ]
}
```

A sticker pack has 1–100 stickers. Each sticker ID is unique within its pack, uses lowercase letters, digits, underscores, or hyphens, and is at most 40 characters. `fallback` is required, at most eight Unicode code points, and appears when a recipient has not installed the same pack. New sends snapshot the selected sticker image and a short semantic label, then deliver them as encrypted media with a pack/sticker identity and fallback. Choose a concise label that describes the emotion or situation, such as `Wave` or `Calm`; it is used in conversation previews and quoted replies, not the source filename. Recipients do not need to install the pack to view the image. Older ID-only messages still depend on an installed matching pack. Google Noto is a removable 40-sticker pack available from the marketplace. Older unprefixed Noto messages retain emoji fallbacks when the pack is removed. Noto Favorites has been retired from the active catalog; existing installations and messages remain usable.

Package the files with a normal ZIP tool, keeping `manifest.json` at the root. Open **Settings → Appearance & language → Browse marketplace → Themes & wallpapers → Install ZIP** for a theme, open an avatar gallery and choose **Install ZIP** for an avatar library, or open **Manage sticker packs → Install ZIP** from the chat sticker pack chooser for stickers. The same screens show marketplace packs with their versions and **Install**, **Reinstall**, or **Replace** actions, plus **Remove** for installed packs. Invalid packs leave installed packs untouched.

### Build and check your ZIP

The [Pack Studio](https://octopusgarage.github.io/marketplace/studio/) on GitHub Pages can build a ZIP from a source folder, verify an existing ZIP, show a small image preview and checksum, and download a creator toolkit with working avatar, theme, and sticker examples plus the command-line checker. It processes files locally in the browser; no pack is uploaded. The builder lists how many unrelated source files it omitted, and the latest selected ZIP or folder owns the result when checks overlap. The Studio is published by the shared marketplace repository after its PR is merged.

Use any image editor or drawing tool to create the images, then save them in the supported format. Clone [OctopusGarage/marketplace](https://github.com/OctopusGarage/marketplace), install its dependencies with `npm ci`, then run:

```bash
npm run pack:build -- ../my-pack ../my-pack.zip
npm run pack:check -- ../my-pack.zip
```

`pack:build` includes only images named in the manifest and an optional `credits.json`, refuses symlinks, and validates the generated ZIP. `pack:check` runs the app's ZIP parser and prints the pack type, image count, size, and SHA-256. To inspect an existing archive, use `npm run pack:check -- site/packs/<id>/<version>/<sha256>.zip`. You can also create a ZIP with a normal archive tool, but `manifest.json` must be at its root, not inside an extra folder.

### What installation checks

The app rejects oversized archives, duplicate ZIP entries, unexpected files, unsafe paths, unsupported image types, bad image signatures, invalid manifest values, and images that its browser engine cannot decode or that exceed 4096 pixels on either side or 16 million pixels total. Marketplace downloads also need to match the catalog's SHA-256 and the selected listing's ID, name, version, type, and avatar category. These checks protect the app's pack format; a checksum proves download integrity relative to the catalog, not that a creator is trustworthy. They cannot guarantee that an image has no maliciously crafted decoder payload, and they do not identify offensive, copyrighted, or otherwise inappropriate artwork. Review previews and the source before importing an unfamiliar pack. A locally installed ZIP does not become public automatically.

## Sticker message delivery

Installing a sticker pack adds a collection to the picker. Receiving one sticker
does not install or fetch the rest of its pack. New sends snapshot the selected
image and use ordinary encrypted media delivery; the attachment checksum binds
the exact bytes. Updating, replacing or uninstalling a pack therefore cannot
change retained new-message artwork. Legacy ID-only messages keep their existing
installed-pack lookup and fallback behavior; their original images cannot be
reconstructed reliably from an ID alone.

For direct messaging, matching installed artwork can supply the image locally.
The desktop prepares only artwork requested by the current account's existing
pending downloads. Without an installed sticker pack, first resolve the scoped
personal catalog through its shared metadata reader. No saved or recent artwork
means zero pending pages on startup, invalidation and sparse repair. Undo-only
rows and pending deletions cannot supply artwork. A failed read stays retryable.
Newly usable local or linked images wake the same worker, while rank changes
alone do not. With a source, read bounded demand pages before loading artwork.
The serial source worker reads one matching pack transiently and registers only
the selected image. Current owner, account and pack-content checks fence awaited
work. Finish paged suffixes before one coalesced fresh-head sweep. Further changes
wait for the next file/catalog event, activation or existing five-minute repair;
registration-triggered notifications must not create an endless preparation loop.
Invalid artwork retains only bounded metadata until its content changes or the
negative entry is evicted; transient failures remain retryable. The optional
in-memory cache is bounded to 128 images and 32 MiB and is
rebuilt for each runtime. Cache eviction permits later preparation; a prior
registration is not permanent completion. A pack ID or sticker ID alone never establishes a match:
the incoming authenticated manifest must match the exact checksum and byte size.

Compatible direct peers exchange only the original signed chunk headers when
local artwork matches. The recipient reconstructs deterministic encrypted chunks
from its local bytes, verifies every original event ID and signature, then uses
the ordinary authorized admission, durable media persistence and exact receipt
path. The headers contain no image payload. Both sender delivery and receiver
recovery can negotiate this optimization. Missing, changed, evicted or invalid
artwork and older peers fall back to ordinary media transfer. Relay-only delivery
and channel media continue using their existing transfer paths. Removing an
installed pack cannot change an image already retained in message history.

The deployed MFM3 media envelope remains unchanged. Its filename carries a
versioned presentation marker; it is never the user-facing name of a recognized
sticker:

- Legacy v1: `mt-sticker-v1-<base64url-no-padding(UTF-8(id + newline + fallback))>.<extension>`.
- Labelled v2: `mt-sticker-v2-<base64url-no-padding(UTF-8(id + newline + fallback + newline + label))>.<extension>`.

Both keep the original ID and fallback rules. The ID is 1–126 lowercase ASCII
letters, digits, colons, periods, underscores or hyphens. The fallback is 1–8
non-control Unicode scalar values, at most 32 UTF-8 bytes. Supported extensions
are `png`, `jpg`, `webp` and `gif`, with matching MIME types. V1 names remain
bounded to 233 ASCII bytes; v2 names are bounded to 255 ASCII bytes including
the extension. A v2 label must be nonempty, trimmed, at most 80 Unicode scalar
values, and contain no controls, surrogate values, bidi formatting characters
(U+061C, U+200E/F, U+202A–202E, U+2066–2069), or U+FEFF. Extra fields and
noncanonical encodings are rejected by both the Rust and TypeScript readers.

New sends clean creator labels, collapse whitespace, and fit them to the name's
remaining UTF-8/base64 budget at whole grapheme boundaries. Prefer short semantic
labels; long pack/sticker IDs leave less room. When no usable label remains,
the sender retains v1 compatibility. The ZIP manifest stays at format 1 and does
not require repackaging. V2 labels belong to the sent message and remain stable
through pack replacement/removal, retries, history reload, linked-device sharing
and backup restoration. Legacy messages can use an available local pack label
as best-effort presentation; their original label cannot be reconstructed from
an unknown ID alone.

Conversation previews, reply banners/quotes, history search, Favorites summaries
and accessible descriptions use `[label]`, or the localized `[Sticker]` when no
label can be recovered. Protected, expired and recalled content takes priority
over that presentation. History and Favorites search match the semantic label
or emoji fallback instead of encoded transport names. Ordinary attachment names
retain their existing behavior. Save-as dialogs suggest a filesystem-safe image
name derived from the sticker label, or `sticker` for unlabelled media, rather
than the encoded marker. Native file notifications use the received v2
label or `[Sticker]` for valid sticker media, subject to the existing focus,
lock, notification-preview and private-mode policy; native notification body
copy remains English like the existing host notifications.

This marker conveys presentation and source identity, never read authorization.
Older media-capable clients show v2 as an ordinary image, without its semantic
sticker treatment. No positional fields, event kinds or file-kind discriminants
are introduced. Artwork is contained in the existing 128-pixel chat area without
cropping or an added bubble. Sticker receipt details use a compact accessible
trigger; receipt still does not mean read or image-download completion.

Sticker payloads must be nonempty and at most 3 MiB, have at most 4096 pixels per
side and 16 million canvas pixels, and decode as their declared format. Animations
are limited to 256 frames and 64 million aggregate canvas pixels. A conservative
four-buffer canvas budget limits animation working buffers to 64 MiB; decoder
allocation limits are additional best-effort checks, not a process memory sandbox.
Complete bytes are validated before durable preview persistence or exposure.

Local recovery retires once retained, authenticated group or own media has a
durable copy, even when that transfer has no recipient completion record.
Later recovery wakes must not decode and overwrite the same completed media.
Missing media remains recoverable, and incoming offers with completion bindings
remain pending until their completion metadata is durable. This local decision
does not authorize network delivery proofs or synthesize recipient receipts.
Incoming group media retains its real bound completion evidence. Already stored
bytes still pass through the existing chunk-reclamation owner: local-only media
can retire its chunks, while sources with other group members retain signed chunks
under the channel replica budget. Skipping a byte rewrite must not skip that policy.
Chunk reclamation remains best-effort; retiring local byte recovery does not assert
that every storage cleanup write succeeded.

Repeated sends can reuse an own-authored, retained, byte-identical sticker
transfer among the last 256 visible messages in the same conversation with the
same expiration deadline. Reuse requires complete verified source chunks;
missing, erased or incompatible sources stage a fresh transfer. File keys are
never reused across recipient conversations, groups or retention scopes. Normal
event reconciliation transfers only missing ciphertext chunks. This is scoped
reuse, not global hash-based discovery or convergent encryption.

A file or sticker sent to several devices is one
[logical file message](../../GLOSSARY.md#conversations-and-history). The sender's
signed identity binding associates its exact destination manifests with that
message; account history, recall and local deletion resolve the binding while
consent and completion keep their device-specific event IDs. Equal artwork,
transfer IDs or timestamps never establish message equivalence. Two intentional
sends therefore remain two messages even when they reuse one transfer.

The binding is supplemental signed metadata carried over authenticated direct
sessions, private sibling reconciliation and encrypted post-office controls.
Existing MFM3 media and account-history card encodings remain unchanged; older
peers ignore the optional metadata and retain ordinary file delivery. Retained
source cards can supply bindings for earlier sends when the original signing
device is still available. After account adoption, an existing historical binding
remains immutable; lazy repair cannot sign an old account's outgoing card with
the newly loaded account certificate. Bindings are persisted in the account's
encrypted storage and included in recovery snapshots using existing signed-event
records.

Every repeated message still needs completion for its exact manifest event.
After ciphertext reclamation, a cached sticker may complete a new compatible
manifest only when retained verified ancestry, source identity/certificate,
recipient account, conversation and immutable transfer metadata agree and the
durable bytes pass their checksum and image validation. A cache path or matching
hash alone cannot create a delivery proof. This preserves exact completion
controls for relay-only delivery as well as direct historical custody checks.

Media retention, authorized source recovery, post-office custody, backup and
linked-device attachment policy belong to the existing file subsystem. Deleting
one message does not remove an image still referenced by another retained
message. Explicit cleanup, expiry and recall keep their existing authority.
A received message or past custody count does not guarantee available image
bytes: an authorized reachable source must still retain them. The interface
shows the fallback and transfer state while missing media is retried. Protected
sending remains unavailable for stickers.

### Install a sticker pack from chat

Click a sticker in an ordinary conversation or choose **View sticker pack**
from its menu. Installed packs open locally. **Install sticker pack** contacts
the displayed catalog and downloads one matching archive without subscribing.
For messages without a source, choose a known catalog. An ID alone cannot
identify an unknown publisher. Keep the single sticker independently if the
original release is unavailable. Protected, expiring and read-only views
do not offer this action.

Stickers sent from installed official and third-party marketplace packs
automatically include the release reference when it fits. Anyone with the
image, including recipients of forwarded copies, can read the full catalog
URL. Use public catalog links. Personal saves strip the reference and never
infer a publisher from a matching local ID.

The optional image metadata uses ASCII `MeshTalkPackV1`, NUL and a compact
JSON array of canonical catalog URL, archive SHA-256 and version. The existing
sticker filename identifies the pack and member. PNG uses a tEXt chunk before
IEND, JPEG a COM segment after SOI, GIF a comment before the trailer and WebP
a trailing MTPK chunk. Keep the existing 3 MiB media ceiling and omit metadata
if it would overflow. The authenticated file checksum covers the transmitted
image including metadata. Local reuse must reproduce those bytes exactly.
Invalid hints confer no download authority. Receipt, scrolling and opening
details make zero publisher requests. Installation checks the pinned release
when available, the listing, archive, member ID and original artwork before
the existing scoped store commits. Replacing a conflicting installation needs
confirmation against its current content token.

## Personal stickers

The signed-in local user and verified account own a private collection in
the native profile's pack database. The picker and message menu use the same
collection. Adding a sticker requires a complete authorized image or resolved
legacy artwork. Protected, pending, failed, recalled and timed messages are
ineligible. Local images use an `image:<sha256>` identity. A saved sticker
retains its original media metadata. A new send uses the ordinary encrypted
media path with its own message and receipt state.

The checksum identifies the exact image bytes. Different sources can refer to
one image. A pack revision can also supply different artwork under the same ID.
New and replaced sticker archives index their members by checksum. Existing
archives acquire this index on demand. A personal image can refer to an indexed
member instead of a second private blob. The final pack that releases a still
referenced image must materialize the checksum-verified bytes in the same
transaction. Missing bytes abort the pack edit.

The local pack database shares identical encoded image payloads under
`images/` across ZIPs. It preserves the remaining bytes and offsets with a
whole-archive checksum in the `MTSZ1` layout. Reads reconstruct and verify the
exact ZIP before handing it to the existing parser. A replacement or removal
drops only unreferenced payloads in the same transaction. Layouts without
usable ranges stay intact. Different compression can produce distinct stored
payloads for one image checksum. Older clients cannot read a split local ZIP
directly. Use the original ZIP or export before downgrading. Linked documents
and chat history keep their separate retention contracts. Native pending
transfer demand can select a personal image by checksum and size. The existing
runtime cache and authenticated delivery checks remain authoritative.

The catalog admits up to 2,048 rows including pending deletions, 2 MiB of
metadata and 256 MiB of referenced images. Each image fits the existing 3 MiB
sticker limit. Only the 24 latest distinct sends enter local recents. The
picker pages 20 items and requests visible images on demand. Opening a message
menu may read the eligible image. The feature adds no polling or startup image
preload. One local undo batch retains the previous order and recent positions
for 12 seconds. Replacement, expiry or undo releases those pins. Reopening a
collection schedules cleanup of any expired batch. Local edits serialize and compare the catalog revision before commit.

Appearance sync uses one private customization document per image under
`.sticker-v1-<sha256>`. A leading dot is outside the installable pack grammar.
Payloads contain a bounded JSON header, a newline and original image bytes.
The existing account-document writer and version order resolve concurrent
publications. Removal publishes a tombstone. A newer tombstone supersedes
an offline tag or position edit. Explicitly adding or restoring an item can
publish it again. Publish pending deletions first to release live capacity.
Unrelated images merge independently. Rank and optional search tags of up to
80 characters travel with each saved image. Chat sends use only the original
media identity, description and artwork. Recents and last category stay local. Recovery uses
the existing library owner and activation or sparse repair triggers.
The shared account-document budgets still apply (128 MiB live and 4,096
ordinary keys). Local acceptance does not guarantee remote publication.
Organize shows pending changes while disabled, over quota or retrying.

Portable collections start with `MTS1` and carry big-endian 32-bit length
prefixed records in oldest-to-newest display order. Import verifies the
checksum and metadata of each record and commits individually. A failure
preserves previously imported entries and retry skips duplicates. Export
includes saved images only and produces an unencrypted file.

## Account-scoped startup appearance

Installed private packs belong to both the local user and the verified
cryptographic account. Startup restores the selected theme from that profile without
hydrating unrelated gallery assets. This does not require a network download or
completion of account synchronization.

One bounded local snapshot loads at startup for installation appearance and one
for the verified device profile. Each holds at most four preference keys, each
value fits the 4 KiB account-preference limit, and each file read stops at 32 KiB.
Edits and linked changes write those snapshots. Idle recovery reuses the
existing linked preference refresh and skips an already restored snapshot.
The installation saves explicit language, base theme and wallpaper visibility.
The WebView can cache those public choices for first paint. Each verified device
profile saves its selected private theme and wallpaper IDs. Local edits remain
pending across restarts while appearance sync is disabled. An acknowledged
linked write clears its matching pending value. The keep-source linking action
can attribute legacy browser selections for themes in the verified library.

The desktop can expose public account/device IDs after its existing keystore
unlock, while durable stores are still opening. That observation is bound to the
current desktop session and startup attempt; it does not grant messaging or
runtime access. Private appearance cannot load from an unverified last-account
identifier. A temporary readiness failure retains the same account's restored
appearance. Logout, account adoption or session replacement revokes the old
scope and its wallpaper CSS, including delayed cache reads.

The application root owns authenticated runtime and appearance startup before the
chat view is downloaded. Its startup canvas uses the same wallpaper composition
as chat and renders private images only for the matching unlocked user, account
and runtime session.

Normal native launches keep the initial window hidden until that authorized
surface and selected local wallpaper are ready for display. The pack owner
records when the selected-theme lookup has settled for the current scope; this
permits display while the lightweight catalog is still loading. Catalog completion
alone does not qualify selected images; transient reads retain the selected ID
without persisting a replacement theme.
Signed-out and locked launches prepare their public entry surfaces. A one-shot
native fallback preserves startup liveness; hidden autostart and explicit user
visibility choices remain authoritative. Full message-store readiness and remote
account synchronization do not delay a locally prepared appearance.

## Marketplace publishing

[OctopusGarage/marketplace](https://github.com/OctopusGarage/marketplace) owns the shared pack specification, validator, creator Studio, source artwork, catalog, and immutable versioned ZIPs. Its GitHub Pages site hosts the public catalog at `https://octopusgarage.github.io/marketplace/catalog.json`. A listing gives the app ID, version, type, supported apps, ZIP size and SHA-256. Mesh Talk checks the catalog path, size, hash, and manifest identity before installing. The catalog currently lists 15 packs; artwork rights review status is marked `pending` for migrated packs and must be checked before reuse elsewhere.

Mesh Talk keeps a snapshot of the 15 ZIPs in `site/market/packs/` for offline tests. Desktop builds include none. This snapshot is not served by Mesh Talk Pages; update it from a reviewed marketplace release when updating the test snapshot. The two repositories have separate PRs and release schedules. Publish the marketplace PR before a Mesh Talk release that relies on its catalog.

The chat sticker chooser searches installed pack names from local metadata. Switching packs loads only the selected artwork; opening **Manage sticker packs** mounts the marketplace browser. Closing management retires its catalog requests.

## Share a pack

To share privately, send your ZIP to another Mesh-Talk user; they can install it locally. For public discovery, open the [Share a customization pack issue form](https://github.com/OctopusGarage/marketplace/issues/new?template=pack_submission.yml) with a preview, a link to your source repository, the ZIP's ID/version and validation output, and image rights/attribution. Issues are for proposals and review; opening one does not publish a pack to the marketplace. For a curated listing, submit a pull request to the marketplace repository with source artwork and a generated catalog entry. Maintainers review technical safety, licensing, attribution, and content before merging; Pages publishes it only after a merge to `main`. The marketplace issue form is the supported public proposal path.

### Subscribe to additional marketplaces

In the appearance marketplace or a contextual pack browser, choose **Manage marketplaces**.
Paste the public HTTPS URL of a `catalog.json`, preview it, then confirm.
The official source is built in. Up to eight additional sources are saved for
each local app user on this device. The source filter applies to the current
pack browser. Each source refreshes independently, and an unavailable source
can show its last valid catalog. Removing a source leaves installed packs
available. Changing a source link preserves the subscription but requires
confirmation before a pack from the new URL can replace a prior installation.

Third-party publishers can use the same schema-version-1 catalog and immutable
`packs/<id>/<version>/<sha256>.zip` paths as the official marketplace. Host the
catalog and archives on the same public HTTPS domain with direct links and
standard TLS. The desktop downloader rejects redirects, private addresses,
nonstandard ports and credential-bearing links. A catalog is limited to
128 KiB and 500 entries. Archives retain the existing 12 MiB limit. Catalog
refresh loads metadata on demand and never installs or updates packs.

The native desktop profile stores the signed-in user's custom catalog URLs.
Changing a link uses the list the user previewed and refuses a concurrent
replacement. Opening the marketplace imports the previous per-user list only
when the native registry is absent. Clearing WebView data after import can
discard fetched catalogs; the registry can fetch them again.

Pack IDs are unique within a catalog. Different sources can list the same
ID, and the app shows each listing separately. The installed library retains
one pack per ID. The download must match the listing's size, SHA-256 and
manifest. An installed pack keeps its source URL and archive SHA-256 locally.
Replacing a pack from another or unknown source needs explicit confirmation
against the current installed state. These hashes validate downloaded content
against its listing. Choose third-party publishers you trust. Catalogs and
source metadata are device-local, and linked-device sync keeps its existing
pack format.

## App icon

In **Settings → Appearance & language → App icon**, import a PNG up to 4 MiB and
2048 × 2048 pixels, or restore the default. Mesh Talk stores a copy on the
current computer so the original file can be moved. The icon preference is
local to the installation.

On macOS the choice applies to the Dock and is restored on launch. On Windows,
choose **Apply to desktop shortcut** to create or update the Mesh Talk custom
shortcut, including after restoring the default. Open that shortcut to launch
Mesh Talk. Application bundles and the system tray keep their bundled icons.

### Built-in defaults on macOS

Every macOS source, Stable and Nightly app bundle includes **Classic**, **Glacier**, **Aurora**, **Obsidian**, **Sorbet**, **Pearl** and **Pine** under **Default app icon**.

<img src="../../frontend/src/assets/default-icons/classic.png" width="56" height="56" alt="Classic"> <img src="../../frontend/src/assets/default-icons/glacier.png" width="56" height="56" alt="Glacier"> <img src="../../frontend/src/assets/default-icons/aurora.png" width="56" height="56" alt="Aurora"> <img src="../../frontend/src/assets/default-icons/graphite.png" width="56" height="56" alt="Obsidian"> <img src="../../frontend/src/assets/default-icons/sorbet.png" width="56" height="56" alt="Sorbet"> <img src="../../frontend/src/assets/default-icons/pearl.png" width="56" height="56" alt="Pearl"> <img src="../../frontend/src/assets/default-icons/pine.png" width="56" height="56" alt="Pine">

Each Launchpad tile centers its artwork within 81.25% of the icon canvas.
For built-in icons the desktop host returns the selected `defaultPreset` and
leaves `desktop` and `brand` empty. The renderer uses the same bundled preview
URL for settings, the in-app logo and selection actions. Classic keeps its
separate transparent mark and tile. Imported themes retain their own artwork
and never inherit the preset preview while active.

The desktop app atomically saves the preset in its existing
`default-app-icon.json` and posts a distributed notification. The signed
`NSDockTilePlugIn` reads that preference when macOS attaches a tile and on a
change notification. The Dock tile automatically uses saved custom desktop artwork
when present. Clearing the custom artwork restores the selected built-in preset. Selecting the active preset again requests a fresh Dock redraw and preserves imported artwork.
Launchpad can continue to show the built-in preset while the Dock shows the custom image.
The running app
restores imported Dock artwork before entering the native event loop. The
normal theme restore at startup also reapplies it alongside the tray artwork. Tray and in-app
artwork continue to use their existing theme owner. The plug-in performs no
work on an idle timer. Earlier preview selections use the same preference.

Obsidian retains the stored Graphite identifier so existing selections carry forward.
The standard Tauri `beforeBundleCommand` prepares the seven images, launcher icon
and architecture-matched Dock plug-in through the existing icon packager. Tauri
copies the prepared files into `Contents` before sealing the app or creating its
DMG and updater payload. Local source builds need Python 3.9 or newer, Xcode
command-line tools and `rsvg-convert` (`brew install librsvg`). The shared Stable
and Nightly workflow installs that renderer. Windows and Linux skip preparation.
No extra packaging command or user download is required.

Nested signing uses the configured Tauri identity, including the existing Apple
certificate environment inputs; temporary signing keychains are removed without
logging passwords. App signing, updater signing and notarization retain their existing owners. Missing resources, mismatched
metadata/architecture or invalid nested signatures fail package verification.
The native collector checks the app inside the DMG and updater; portable release
acceptance additionally compares the launcher and complete signed kit byte identity
between those roles. Runtime switches leave installed bundle resources read-only.

The packager's two-path command remains available for disposable native fixtures;
it uses the same generator and deliberately applies a development signature.
It is not a required installation step. Package-size comparison follows the
[manual package budget](../updates.md#manual-package-size-budgets).

Run `python3 src-tauri/macos/default-icons/verify.py` on macOS 15. Its disposable
bundle exercises preference restoration and preset redraws in Apple's Dock
plug-in host. On macOS 15.4.1 the four host callbacks completed in 5–7 ms in
one warm run. Visible Launchpad pixels, the active app's custom Dock image and
notifications require separate visual acceptance. Standard packaged app, DMG and
updater checks are also required; the host fixture does not establish actual
installer or visible Launchpad behavior.

## Desktop app icon libraries

Open **Settings → Appearance & language → Browse marketplace → App icon**. Choose a design
to apply all artwork supplied by that design. macOS supports the Dock and menu
bar status icon. Windows supports the Mesh Talk desktop shortcut, system tray,
and live window icon, including the running taskbar button. Linux supports the
tray and live window where the desktop environment displays them. The application logo in the sidebar, sign-in screen
and About dialog can change on all three platforms.

Each design may also specify optional `brandText` for the application display name.
It accepts up to 32 Unicode code points on one line. A missing or blank value
uses the default Mesh-Talk heading.

Each new theme can independently supply desktop, tray, brand and window
artwork. The in-app logo uses brand artwork first, then desktop artwork, then its default. Other missing artwork uses the default for that surface. When tray
customization is enabled, Windows and Linux scale down the window, desktop or
brand artwork in that order, falling back to the supplied tray image. macOS
uses the tray image directly for its template icon. Legacy packs
continue to supply their primary image for the Dock or Windows shortcut.
**Restore default** clears the active theme and refreshes an existing Mesh
Talk shortcut to the default. Windows reports a partial application if it
cannot create or refresh the shortcut. The button to apply the shortcut
remains available for retry and for an imported PNG.

The official schema-1 catalog puts theme packs in the optional
`appIconThemePacks` array. Older clients still read the existing `packs`
and `appIconPacks` arrays. Browsing and downloading are on demand and preview
payloads are released when the gallery closes. Only the selected theme is
stored on the device. Startup uses that local record and never downloads the
library or modifies a Windows shortcut. Notifications, installed executables
and signed application bundles keep their packaged identity and artwork.
Windows taskbar pinning and shell presentation remain under system control.

The client checks exact archive size, hash and manifest identity before
previewing up to 24 designs. All referenced images are 512 × 512 PNGs up
to 512 KiB each and remain subject to the existing ZIP limits. An invalid
pack leaves the previously saved theme intact.
