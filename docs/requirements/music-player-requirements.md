# Mesh Music on Mesh Drive

**Status:** Proposed [roadmap feature](../roadmap.md#music-playback-on-mesh-drive).
Mesh Music is a candidate for the first [independently installed application](plugin-requirements.md).
The packaging format, runtime and supported codecs remain open.

A listener can play a personal collection without an internet connection,
a streaming subscription or another user online. Later, a listener away
from home can play one album from an authorized home device without copying
the entire library to a phone. Chat and ordinary file transfers must work
without Music installed.

## First release for desktop

- Let the listener choose local files or folders and tracks already in
  [My drive](../features/mesh-drive.md#personal-files). Offer local references so a
  large existing collection need not be duplicated. Make importing an
  independent copy into Drive an explicit action. Local playback must work
  with Drive disabled.
- Browse and search by title, artist and album. Read embedded artwork and
  metadata on demand, fall back to filenames and support local lyrics.
  Show the source and availability of each track. Let the listener locate
  a moved file, retry a missing source or skip an unsupported track.
- Maintain a queue, playlists, liked tracks and recent plays. Support play,
  pause, previous, next, seeking, volume, shuffle, repeat one and repeat all.
  Document supported formats per platform and test lossless playback with
  representative files before advertising it.
- Keep a mini-player available across workspaces. Switching to chat keeps
  playback going. Support system media controls where available. Pause or
  lower music for voice messages and calls. Resume only if Music interrupted
  playback and the listener has not since paused or changed the track.
- Keep playlists and listening history private to the local user and account
  on this device. Preserve them across restarts and WebView storage resets.
  Removing a playlist entry must leave the original file untouched.

## Personal streaming and offline listening

Start with a reachable linked device. Preserve the explicit access choices
in [Drive device sync](../features/mesh-drive.md#selective-device-sync). Selecting a
remote track for playback must not silently import it or start a full sync.

- Start playback before the entire file arrives. Bound buffering, support
  seeking and discard obsolete reads after a seek or track change. Report
  loss of connectivity, offer retry and preserve the last playable position.
- Distinguish a recording, an encoded file and the devices serving it.
  Two encodings may represent the same song. Only switch automatically
  between [matching copies](../features/mesh-drive.md#network-resources) after checking
  content identity, file revision and current access at the new source.
- Separate temporary buffering from an explicit offline save. Show disk
  usage, allow cache clearing and identify which tracks will play offline.
  Explain when a saved copy remains independent of the original grant.
- Let linked devices opt into playlist and position sync. A playlist entry
  conveys no file access. Preserve unavailable entries and let the listener
  choose whether to continue playback on another device.
- Validate [mobile PWA](../roadmap.md#mobile-pwa-and-paired-communication-nodes)
  playback on physical phones, including lock screen controls, background
  suspension, network changes, storage eviction and recovery.

A home computer or NAS must be reachable unless another authorized source
or a local copy is available. Today only the original device can claim
[encrypted office copies](../features/mesh-drive.md#encrypted-office-copies). Evaluate
office-backed playback separately from repair and from an explicitly
published [post office library](../features/mesh-drive.md#post-office-library). Do not
promise availability from an office receipt alone.

## Sharing and listening together

1. Start with ordinary audio attachments. A recipient without Music can
   still use the normal file actions. Receiving a message never installs
   software, starts playback or prompts for file access.
2. Let a listener share a track reference or playlist with selected contacts
   or a group. Preview the disclosed metadata and audience before sending.
   Keep access to files separate from the list. Use [Drive sharing](../features/mesh-drive.md#sharing)
   and [group files](../features/mesh-drive.md#group-files) for authorized content.
   Evaluate folder grants and collaborative playlists separately, including
   how future additions and membership changes affect access.
3. Later, evaluate opt-in listening rooms, shared queues and posts to Moments.
   When participants already have matching audio, synchronize playback
   position and controls. Each participant needs an authorized source.
   Joining a room must never publish a library or listening history.

Public music indexing, automatic library broadcasts and an online music
catalog are outside this proposal.

## Acceptance scenarios

| Scenario | Required evidence |
| --- | --- |
| Install without upgrading chat | On a fixed desktop release, install a signed Music package offline, upgrade it independently and recover from an interrupted update. Chat remains usable with Music missing, incompatible or stalled. |
| Play while chatting | Play a local album offline, switch workspaces, seek, take a call and pause manually during the interruption. Verify that music stays paused and the queue survives. |
| Stop and reinstall | Verify that hiding the shortcut keeps an active session visible. Disable Music, lock, sign out, switch accounts or revoke access during a read. Stop affected playback and reject late results. Uninstall frees program space. Reinstall recovers retained playlists without restoring revoked access. |
| Lose a remote source | Disconnect during a seek. Resume only from a verified, authorized matching source or show an actionable unavailable state. A different file with the same name must never take over. |
| Share across versions | Send an ordinary attachment to a peer without Music. Separately revoke a shared track grant and verify that a playlist cannot reopen it. Preserve independently saved copies. |
| Return to idle | Compare chat alone, Music installed but inactive, active playback and stopped playback under the [performance requirements](../performance-requirements.md). Record startup time, chat responsiveness, CPU, memory, network, cache growth and release of workers and subscriptions. No startup library scan or idle polling. |

Before migration, compare [package sizes](../updates.md#manual-package-size-budgets)
including the host runtime. Exercise large libraries with paged browsing,
bounded indexing and artwork eviction. Record measured limits for time to
first audio, seeking and buffer size on local and remote sources separately.
