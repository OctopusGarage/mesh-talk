type Playhead = { current: () => boolean; seconds: number };

// WKWebView can finish a seek and run its clock to the end without
// presenting another frame after an interrupted range request.
export function macVideoRecovery(current: () => boolean, fallback: () => void) {
  let sample:
    | {
        clip: HTMLVideoElement;
        point: Playhead;
        frames: number;
        seconds: number;
        chunks: number;
        heldRate?: number;
      }
    | undefined;
  let correction: number | undefined;
  let generation = 0;
  let reloads = 0;

  function reset(seek?: number) {
    if (
      seek === undefined ||
      correction === undefined ||
      Math.abs(seek - correction) > 0.1
    )
      correction = undefined;
    generation++;
    if (sample?.heldRate && sample.clip.playbackRate === 0)
      sample.clip.playbackRate = sample.heldRate;
    sample = undefined;
  }

  function observe(
    clip: HTMLVideoElement,
    point: Playhead,
    chunks: number,
    available: boolean,
  ) {
    if (
      !current() ||
      !point.current() ||
      clip.paused ||
      clip.ended ||
      clip.error ||
      clip.seeking
    )
      return;
    const frames = clip.getVideoPlaybackQuality?.().totalVideoFrames;
    const seconds = clip.currentTime;
    if (frames === undefined || !Number.isFinite(seconds)) return;
    // On a weak link, WebKit can run the reloaded clock before the first
    // frame. Realign that seek once, never a subsequent user seek.
    if (correction !== undefined && clip.playbackRate > 0) {
      if (seconds - correction >= 2 * clip.playbackRate) {
        const target = correction;
        reset();
        point.seconds = target;
        clip.currentTime = target;
        return;
      }
      if (frames) correction = undefined;
    }
    // After the correction a second outage can strand the decoder at zero.
    if (!frames && (!reloads || correction !== undefined)) return;
    if (
      !sample ||
      sample.frames !== frames ||
      seconds < sample.seconds ||
      (frames > 0 &&
        chunks > sample.chunks &&
        seconds - sample.seconds < 0.5 * clip.playbackRate)
    ) {
      reset();
      if (!available) sample = { clip, point, frames, seconds, chunks };
      return;
    }
    // Frame counts arrive in bursts. Give healthy playback time to advance.
    const rate = sample.heldRate ?? clip.playbackRate;
    if (rate <= 0 || seconds - sample.seconds < 2 * rate) return;
    point.seconds = sample.seconds;
    // If even the corrective seek produced no frames, intermediate chunks
    // may still be far from the target. Save the last reload for completion.
    if (!available && (!frames || chunks <= sample.chunks)) {
      // Prevent a spurious ended event while leaving pause and seek usable.
      sample.heldRate = rate;
      clip.playbackRate = 0;
      return;
    }
    reset();
    if (reloads++ >= 2) return fallback();
    const attempt = generation;
    // Seeking alone leaves WebKit attached to the failed resource. Reload
    // through the same authorized URL, preserving the user's play request.
    correction = point.seconds;
    clip.load();
    clip.currentTime = point.seconds;
    clip.playbackRate = rate;
    void clip.play().catch((error) => {
      if (
        attempt === generation &&
        current() &&
        point.current() &&
        error?.name !== "AbortError"
      )
        fallback();
    });
  }

  return {
    observe,
    reset,
    progress(chunks: number, available: boolean) {
      if (sample?.heldRate)
        observe(sample.clip, sample.point, chunks, available);
    },
  };
}
