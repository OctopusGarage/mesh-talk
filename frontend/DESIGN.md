# Mesh-Talk visual system — Quiet signal

Mesh-Talk is a desktop messenger for sustained use. The interface keeps the conversation as the primary reading plane. Navigation and composition form a stable frame around it. The visual language is calm and precise: warm mineral paper in light mode, charcoal green ink in dark mode, and one verdigris signal accent. The product never uses decoration to imply encryption or delivery state.

## Foundations

Tokens live in `src/index.css`; Tailwind maps them in `tailwind.config.js`. The standard light and dark palettes share the same geometry. OLED preserves a true-black canvas. Argentina, Barcelona, Messi, and Nature remain optional personal palettes with their own accents and wallpapers. In light branded themes, the wallpaper scrim is strong enough to keep messages and timestamps legible. Wallpaper can be disabled.

| Layer              | Treatment                                                               | Role                                                 |
| ------------------ | ----------------------------------------------------------------------- | ---------------------------------------------------- |
| Navigation rail    | `--shell-rail`, quiet directional light, hairline divider               | Conversations, search, tools, account and connection |
| Conversation plane | `--conversation-surface`, restrained ambient light                      | Reading messages                                     |
| Composer dock      | `--composer-surface`, top divider and subtle upward separation          | Stable writing area                                  |
| Floating surface   | `--popover`, `--card`, tinted elevation                                 | Menus and dialogs only                               |
| Structure          | `--border`, `--input`                                                   | Separators and input boundaries                      |
| Signal             | `--signal`, `--primary`                                                 | Focus, selection, primary action                     |
| Status             | `--presence-online`, `--presence-recent`, `--verified`, `--destructive` | Meaning always paired with text or an icon           |
| Own message        | `--bubble-own`                                                          | A distinct but comfortable message fill              |

## Type, density and shape

The operating system UI font is the body font. Locally bundled Space Grotesk gives brand names, conversation titles and dialog headings a distinct voice without changing message readability. Monospace is reserved for fingerprints, safety numbers, IDs, ports and numeric progress. Message text defaults to 0.9375rem (15px at the standard browser size) with 1.5 line height. The preview uses the same scale, with 1rem and 1.125rem for larger choices. The composer keeps a stable 0.9375rem size. Use 17px conversation titles, 14px conversation names and 12px previews and timestamps. Navigation labels and settings descriptions are 13px. Keep explanatory text regular and reserve heavier weights for headings and active or unread names. Leave font smoothing to the platform. Section labels are small, tracked capitals. Dialog titles and important empty-state headings are 16–18px. The sign-in product name is 24px.

Spacing follows a 4px unit. A conversation row has a 56px minimum height: its label opens the conversation, while a contact avatar opens that person's profile. Outer surfaces use a 10px radius, with smaller controls nested inside. The selected row has a quiet fill and a 2px signal edge; color alone is not the sole locator because its position and selected state are also exposed semantically.

## Application frame

The sidebar defaults to 284px and remains user resizable. Search is directly below the app mark. Conversations are grouped into pinned, direct messages and channels. Row actions appear on hover and keyboard focus and remain available on touch. Arrow keys move through conversation options. Received files occupies one utility row above the account summary. Connection and Settings sit in the footer menu alongside Link a device and About, keeping the conversation rail compact at every window height.

The conversation header identifies the contact or channel, with history, membership, call and verification beside that identity. Contact identities and channel authors open one member card showing full account and device IDs, presence, and known network endpoints. Missing endpoints are stated explicitly; a known endpoint can be a relay, not a physical location. A separate message action preserves the direct-message shortcut in member lists. The message log and composer share an 820px maximum content width. Messages have distinct sent and received fills; delivery denotes account receipt, never a read receipt. Replies, mentions, pending or failed sends and file transfer retain distinct visible states.

The composer is a stable bottom dock. Attachment, media, expression and send controls remain near the input, and the tool row can collapse for a quieter writing area. Menus and dialogs use the same solid surfaces, hairline structure, typography and elevation. Settings retain a navigable category list with one focused page at a time. Category pages reuse a shared acknowledged settings snapshot and accessible row/status patterns. Network disclosure and relay permissions are separate from local device privacy, and destructive retention reductions require confirmation; sign-in and identity creation use the same input and button system as the signed-in app.

## States and accessibility

Incoming photos retain an opaque, bounded media frame over personalized wallpapers.
A static photo glyph marks waiting; a 48px radial indicator shows measured chunk
progress, with state text and total size beneath it. Generic filenames remain in
accessible names and details. The preparing surface stays until the current image
loads, then dissolves in 180ms (80ms with reduced motion); known cached images do
not replay preparation. Progress transitions last 160ms and stop under reduced
motion. Decoded images preserve their original proportions, and file availability,
preview failures, consent and delayed message arrival keep their separate meanings.

Outgoing images and stickers keep the exact locally captured artwork while the
canonical file source decodes. Stickers retain their original 128px artwork stage without a text-message bubble;
legacy, selected, waiting fallback and decoded artwork use the same size. Photos retain the
selected image proportions. Replacing identical artwork happens without replaying
a loading phase. Preview URLs are presentation only: at most eight images, three
MiB each and twelve MiB total, reclaimed after thirty seconds or earlier on
canonical decode and owner retirement. Protected and read-only views never use
them. File cards put transfer status in their secondary line. Expression and photo
messages keep sending, waiting and receipt state in the existing message footer;
no floating capsule, percentage or file-transfer label obscures their content.
Unknown outgoing photo geometry uses a compact 192px-wide provisional frame with
a static image glyph and an accessible preparation label. Once decoded, photos
retain their actual proportions within the existing 320px bounds. Incoming
photo download/consent/unavailable controls retain their separate meanings.
Percentages and remaining time on real file cards come only from measured
transfer observations, and byte completion remains confirmation pending.

Ordinary Unicode emoji remain text; stickers remain distinct artwork. Telegram distinguishes
[small inline custom emoji from standalone stickers](https://telegram.org/faq#stickers-emoji-and-reactions).
The [Signal status model](https://support.signal.org/hc/en-us/articles/360007320751-How-do-I-know-if-my-message-was-delivered-or-read)
reinforces keeping sending and delivery distinct; Mesh Talk retains its own
account/file-offer receipt authority rather than copying cloud-service states.

Empty conversation and no-selection states have a quiet concentric motif, a clear explanation and the existing next action. Loading, connection, offline and error states say what is happening and offer retry or diagnostics when available. Technical values remain selectable and easy to compare. Text and controls must wrap or truncate within their pane, including long names, identifiers, messages and filenames.

Group member lists show people, their presence and account role. Device counts, routing identities and per-device sharing state stay out of the list. Personal sharing options live in Group settings.

Direct chat headers and contact rows show presence on the avatar. In the
header, keep the status visible below the name, including the time since the
last known local observation when offline. Truncate to one line and retain
the full status on hover and in the profile button description. Reserve the
sidebar contact subtitle for drafts and the latest visible message summary. Center the name when neither exists. Keep protection and local
concealment in previews and their tooltips. Profiles and group member lists
use one concise status line with recent local observation history when offline.
Physical LAN observations expire at 15 seconds; cross-network observations keep
Online for 120 seconds from their last valid public observation. Fresh device
evidence remains independently bounded. A slow quality hint clears after thirty
healthy seconds and renewed public evidence, avoiding flicker. Withdrawal is
immediate. Returning observations use the existing five-second confirmation;
delivery progresses independently. The member profile shows fresh devices and
their overlapping discovery sources without turning tolerance into fresh evidence.
Group headers use accepted account totals and known-online people counts, with
unresolved device memberships stated separately. Source provenance does not imply
physical location or successful communication. A compact status disclosure in
the sidebar's connection footer announces unavailable online updates and retry.
It never overlays the conversation header. Expanding it explains potentially
stale indicators and reveals the latest refresh error; long errors wrap and
scroll within the footer. Successful refresh removes the notice. Evidence
continues to expire independently of this presentation.

Keep feature names on one line at the minimum rail width. Use a small outline flask for experimental features and an eye for previews. Reveal the stage and explanation on hover or keyboard focus. Touch users can read both in Early access. Keep security warnings, active errors and irreversible consequences visible.

Controls need accessible names, keyboard focus indicators and at least the existing touch target sizes. Native buttons handle Enter and Space. Escape exits an inline profile edit before closing the dialog. Leave composition keys to the input method. Find (Command+F on macOS, Control+F on other desktops) opens message search from chat. In a searchable dialog it focuses and selects the first visible search field. Canceling a keyboard search restores the previous focus when available. Settings navigation follows its axis with arrow keys. Home and End move focus to the first and last category. Activate a category with Enter or Space. Keep wide rows stationary on press and reserve scale feedback for icon buttons. Popovers and dialogs enter in 125–150ms and exit in 100ms. Ordinary message reading does not animate on entry. Reduced-motion settings remove spatial movement while preserving 80ms color and opacity feedback; progress that would otherwise be shown by a spinner has readable text. Theme previews use the actual canvas, signal and rail tokens. At narrow widths, the existing responsive conversation behavior remains intact; at short heights, dialogs scroll and tools remain reachable. Title-bar drag regions and native control insets remain clear on macOS, Windows and Linux.

Message receipt and copy signals sit beside the timestamp below each bubble.
Use small Lucide icons: a clock for awaiting receipt, a check for recipient
confirmation, a copy icon with 1 or 2+ for member copies, and an inbox for
post-office custody. An unknown copy observation uses a question mark beside
the copy icon; zero confirmed member copies uses the icon alone. Keep neutral
color and accessible names. Group copy evidence never uses delivery check marks.
Selecting a signal expands its explanation in the message flow; hover and focus
do not open overlays. Enter/Space toggles the disclosure, Escape collapses it
and restores focus. Reset disclosure on message, conversation or session changes.
Failure text, retry actions and file byte progress retain their separate meaning.

### Message reactions

Message rows show actual reaction chips only. Keep the complete reaction summary
in the message context menu, including read-only inspection. Empty or loading
projections never add an inline action or placeholder beneath each message.

### Desktop controls

Use AppSelect for single-choice fields and DisclosureSummary for text disclosures.
Keep the underlying form control and details element responsible for activation.
The arrow toward the reading direction expands a disclosure and the opposite
arrow collapses it. Keep focus on the summary. Use the platform shortcut label
alongside the action, with the binding exposed separately to assistive technology.
Use the accent surface and its paired foreground for focus on menu rows,
disclosures and single-choice triggers. Keep the row free of focus outlines
and ring shadows. When the current category already uses that fill, distinguish
keyboard focus from selection. Preserve system outlines in forced colors.
Checkboxes and radios keep their own focus indicator and use the system renderer
in forced colors. A pressed row changes color without shifting adjacent content.

### Interaction motion

The shared JS curve is cubic-bezier(0.22, 1, 0.36, 1). Floating surfaces enter in 125–150ms and exit in 100ms through Radix presence. Pointer-selected tabs move a measured background in 170ms; keyboard selection updates immediately. Trigger resize observations keep the background aligned when labels change inside a fixed-size list. Only the absolute background interpolates its dimensions; neighboring controls retain their layout. Hidden or unmeasured tabs retain the ordinary selected background. Workspace and settings markers travel between visible destinations on pointer selection. Keyboard focus updates immediately. Reaction press feedback affects the emoji. A changed count settles in 150ms, and the delivery check appears only on a transition from awaiting to delivered for the same message. Neither effect replays when history mounts.

Measured file progress interpolates transforms over 100ms with linear timing. Its presentation fades out over 120ms when the authoritative transfer becomes inactive or delivered; byte completion alone remains confirmation pending. Image previews expand from a visible decoded thumbnail in 220ms. Closing may reverse that movement while the backdrop fades. An unavailable or clipped thumbnail and a zoomed or panned image fall back to opacity. During a timed reveal of a locally concealed image, recognized text is selectable and read-only so automatic concealment cannot discard corrections. Reduced motion uses an 80ms fade. Pan and zoom stay on a separate inner surface. Welcome content enters once per mount in a bounded 280ms sequence, then stays still. Confirmed device linking may show a brief check entrance; errors never receive a success mark. No motion delays protocol actions, invents progress, or animates historical message entry.

Live-message entrance requires explicit live arrival evidence or a local pending intent with a client ID. Conversation, account and runtime scopes invalidate prior eligibility before rendering; history, search context and reading older messages suppress entrances. Eligibility survives deferred virtual row mounting and is consumed by the first committed row mount.

Message entrances observe the live system motion preference directly: enabling reduced motion stops active movement and settles messages immediately, including recalled messages. Successful account linking closes the pairing form and shows an eight-second dismissible confirmation above the viewport edge. This feedback survives node/runtime replacement but is scoped to the originating desktop owner and generation.

Pending composer images reserve a 160 × 80 frame before their local URL or decoded pixels are ready, keeping keyboard paste immediate and avoiding decode-driven layout shifts. Video poster caches retain original source dimensions atomically with the bounded JPEG, so the player starts with the same aspect ratio and natural-size ceiling before metadata arrives. Both sending and receiving progress use the same 100ms linear transform interpolation. Short desktop authentication uses the existing two-column layout through 740px of height so native credential guidance does not push the primary action below the first viewport.

Video players and their native controls stay outside shared-element projection. Video lightboxes retain the background opacity transition and mount the player at its final geometry; image lightboxes retain their shared-element transition. Do not delay autoplay or retain idle video decoders to hide startup work. Native performance evidence must separate foreground interface frame intervals from video presentation and decoding metrics; hidden-window samples cannot establish playback smoothness.

Routine sending uses a small clock beside the timestamp, with an accessible
sending label. Conversation-level account-operation panels must not duplicate
attachment sending or expose technical ticket controls during ordinary messaging;
explicit management dialogs retain those controls. Failures remain actionable.
