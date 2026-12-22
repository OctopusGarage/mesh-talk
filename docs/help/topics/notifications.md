# Control notifications and message previews

Choose whether notifications appear and whether they include message content.

## Change notification behavior

1. Open **More → Settings → Notifications & calls**.
2. Review notifications and message previews.
3. Turn voice and video calls on or off. When calling is on, you can choose a ringtone.
4. Check the operating system's notification permission if the app's saved setting is enabled but no notification appears.

On macOS, if Mesh-Talk is missing from the system notification list, use **Allow notifications** in the app first and respond to the native permission prompt. If permission was already denied, use **Open system settings** instead. Return to the app to recheck the current status.

Disabling notifications retains the saved preview preference while making it inactive. Privacy & security shows preview status and links to this same editor.

## Choose a message sound

In **Notifications & calls**, turn **Message sound** on or off independently of
previews and call ringtones. It plays when the app is in the background and
a message qualifies for a notification. Press **Preview** to hear the selected sound.

- **Mesh Original** starts with Relay. Group mentions, successful linking and
  failed sends or pairing have distinct cues. Optional send and file save sounds
  start off. The send cue confirms local acceptance only. Check delivery status
  separately.
- **Quiet** starts with Felt, halves message volume and silences action sounds.
- **Classic** starts with Chime and uses the same tone for mentions and messages.
  Existing accounts keep their saved sound and start with this profile.

Choose Prism for a brighter alert or pick any other built-in tone. Switching
profiles keeps an imported clip. Selecting
a built-in tone replaces the local copy of any imported sound. Use **Choose sound** to import a local
MP3 or WAV up to 512 KiB and 10 seconds long. **Preview** plays up to the first
three seconds. **Use default** restores the current profile’s tone. This device keeps
your choice for the signed-in account even if you move the original file.

## Mute a group

Open the group conversation's action menu and choose **Mute group notifications**.
Ordinary messages remain unread and searchable, but show a neutral dot and do not
increase the application or tray badge or trigger desktop notifications. Choose
**Unmute group notifications** to restore counts; old alerts are not replayed.
The preference is saved for this account on this device.

An existing display-name `@mention` retains attention and notification eligibility,
subject to global notifications, active conversation visibility and privacy rules.
Display-name matching is not a verified identity target and may be ambiguous when
names overlap. Broadcast mentions and announcements gain no special exception.

## Protect previews

A device privacy preset can change message previews along with local locking and clipboard protections. After applying a preset, review the resulting values. Individual changes can produce the **Custom** privacy state.

See [Privacy controls](privacy.md) to separate local screen protection from network visibility.

## Further reference

[Device privacy and notifications](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/privacy-controls.md)
