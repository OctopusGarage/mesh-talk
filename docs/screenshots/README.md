# Desktop screenshots

These images show the current React interface against deterministic demo data.
`app-conversations` and `app-verification` have dark and light variants; the
three `hero-*` captures show optional Barcelona, Argentina and Messi themes.
They are UI examples, not captures of a real network or evidence of message delivery.

The capture renders a 1280 × 800 CSS-pixel viewport at native 2× pixel density,
producing 2560 × 1600 PNGs. This renders text and controls at the target density;
upscaling an existing screenshot does not provide equivalent detail.
The website uses lossless WebP at 1280 and 2560 pixels through responsive image
candidates. Enlarged views and ordinary image links use the full-resolution file.
The root README reuses the website assets and links to full-resolution files.
`docs/screenshots/` also retains the 1280-pixel themed and settings exports for
other documentation embeds.

To refresh them after a frontend visual change (requires `cwebp`):

```bash
cd frontend
MESH_TALK_CAPTURE_SITE=1 npm run e2e -- --reporter=line e2e/site-capture.spec.ts
MESH_TALK_CAPTURE_SITE=1 MESH_TALK_CAPTURE_LIGHT=1 npm run e2e -- --reporter=line e2e/site-capture.spec.ts
cd ..
for capture_name in app-conversations app-verification app-conversations-light app-verification-light hero-barcelona hero-argentina hero-messi verify settings themes stickers avatars-players avatars-clubs; do
  capture_png="tmp/site-captures/$capture_name.png"
  cwebp -quiet -lossless -m 6 "$capture_png" -o "site/screenshots/$capture_name@2x.webp"
  cwebp -quiet -lossless -m 6 -resize 1280 800 "$capture_png" -o "site/screenshots/$capture_name.webp"
  case "$capture_name" in
    app-*) ;;
    *) cp "site/screenshots/$capture_name.webp" "docs/screenshots/$capture_name.webp" ;;
  esac
done
```

The maintained capture seeds the Google Noto pack and decodes all 40 sticker
images before saving the picker. It uses mocked Tauri IPC, waits for message and avatar content,
and uses reduced motion for stable frames. It asserts the native PNG dimensions.
Review every image before committing it, and keep descriptions accurate. Public
browser tests check Retina image selection, mobile candidates, decoded theme
switches and full-resolution viewer links.

## Landing page clips

Use a light sender and a dark recipient for the illustrated hero exchange.
Keep its final conversation readable with motion disabled. Link the light window to
messaging and the dark window to file transfers. Workflow cards reuse the
same posters and MP4 files. Keep direct file links without JavaScript. A `#tour-<clip>` link selects a clip.
Append a lowercase English scene slug to start at a specific chapter, such
as `#tour-files/group` or `#tour-devices/reconnect`. Unknown chapters start
at the beginning. A manual visit highlights the chapter without fetching
media until playback. Keep each chapter label on one line in every locale.
When enlarged text needs more room, wrap whole buttons and keep the highlight
on the selected button. On narrow screens the numbered window selector crops
the same recording and wraps its active English cue within the selected
window. Return to the full composition when the recording changes layout.
Request only the active MP4 after the stage becomes visible and selection settles.
Present the tour as silent moving images. Keep playback chrome, duration,
progress and close controls off the artwork. Fade from cover to first frame.
Use the frame or the text action below the thumbnails to pause or retry.
Start muted and advance on completion. Respect manual pause and dismissal.
Pause offscreen or in background tabs. Only resume automatic playback interrupted
by visibility changes. Keep the scroll position fixed during clip changes and
center the selected thumbnail inside its strip after resizing. When editing a
recording, check the scene offsets and English cues together. Scene buttons seek
within the same player. Highlight the current scene on playback and seek. Release the player on dismissal and
switches. Reduced motion and data saving default to manual playback. Preserve
direct MP4 links without JavaScript.

For theme comparison, frame the default and themed captures around the same
conversation. Support both dragging the divider and adjusting the range by
keyboard. Keep the selected theme available at full resolution. Match the
default chat, comparison and verification captures to the page appearance.
A successful theme selection also updates the illustrative sticker preview.
Copy each pack's manifest wallpaper unchanged to `site/screenshots/theme-<id>`
with its original extension when refreshing Messi, Barcelona and Argentina.
The comparison hint runs once and yields to pointer and keyboard input.

The two-person example keeps one note on the page. Normal messages appear
immediately. Simulated verification reveals protected text for 30 seconds
without collecting a credential. View once clears the note five seconds after
opening. Replacement, reset and page exit cancel the previous deadline.

Each network tab selects a distinct topology with matching packet paths.
Pause, reset, visibility changes and reduced motion must stop obsolete motion.
The offline simulation assumes approved transfers and copy sharing. Distinguish
a retained encrypted copy from receipt by each member. With every source offline,
leave the file unavailable until a holder reconnects. Reset restores the initial
devices and clears all simulated copies.

Lead the single-row video carousel with a short montage, then show messaging,
calls, annotated screenshots, file and folder transfers,
Message Yourself, offline group delivery, protected and expiring messages,
temporary chats and customization in that order.
Keep the overview and nine silent clips in `site/screenshots/tour-*.mp4`.
Export the recorded React interface at 1280 × 800 with demo data, a visible pointer
and normal motion. Trim startup and teardown. Show the outcome of each action.
Keep detailed work such as annotation and customization full size. Pair
sender and recipient for video delivery, the annotated image and protected
message reveal. Show playback of the animated chart. Pair both call windows
for the avatars, invitation, answer, connected state and hang-up. Use
synthetic camera feeds. Continue in the same clip with a three-way voice
meeting. Show participants joining, muting, leaving and ending the meeting.
Verify that each participant receives both remote audio tracks before
recording the connected state.

Label each device and dim offline windows. In Message Yourself, send a note
and file while the other device is offline. Show the file card arriving after
reconnection, then download from the available source and show the saved
path. For group delivery, show post office custody before the sender goes
offline. Bring two members back separately and verify each message appears
once on all three devices. The status strips are video annotations.

Start transfers in a direct chat, then show the sender and two group members
side by side. Identify each view and show independent progress and matching
saved names for the file and folder. Keep completed items complete. For
temporary chats, show the selected participants, lifetime, all three
perspectives and automatic expiry. Advance the demo clock to the last four
seconds and let the app close the conversation on all three devices. The
countdown is a video annotation. Keep it separate from manual closure.

Use one hidden native subtitle track to time short explanations of time jumps,
custody and device roles. Render its active cue once with the clip icon and
accent. On narrow screens, share the story row with the cue so it never covers
the miniature windows. Use the overlay for a magnified window and fullscreen. Keep the English cues in `site/site.js` aligned
with the edited clips. The captions match the recorded English interface
across all site languages. Localize the carousel titles and navigation.
Avoid covering the message bubbles and controls. Check language switching,
seeking and dismissal with a clip open.

Apply the theme and avatar and show the sent sticker in the conversation.
Choose **Verify to view** for the privacy demo. Show masked demo password
entry on the recipient device, then reveal and hide the body while the sender
view stays concealed. Keep the password flow distinct from native macOS
authentication. Show the expiry timer starting at send time and skip ahead
to the last seconds. Temporary concealment after viewing is reversible.
The clips demonstrate UI behavior with simulated connectivity, custody,
synchronization and transfer progress.
Use H.264, 4:2:0 and fast start. Export a matching WebP cover for each clip from a clear action
frame. Keep the covers and direct links usable without JavaScript.
Use Nature landscapes and Cat Acrylic portraits with fictional studio
conversations. Keep names, profile descriptions and messages consistent.

Publish these small files with Pages. Load only the chosen clip on activation,
pause offscreen or on tab hide and release the source on dismissal or slide change. Check the built localized
links and actual playback separately. Reassess a dedicated public R2 bucket
on a custom domain if repeated media downloads pressure the Pages bandwidth
budget or frequent replacements materially grow repository history.
