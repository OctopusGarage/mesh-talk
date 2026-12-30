import { scheduleRefreshDeadline } from "@/lib/recoveryRefresh";
import {
  describeVideo,
  RangeUnavailable,
  videoInput,
  videoSegments,
} from "./mediaSourceVideoSegments";

// Audio and video fragment boundaries can differ by a few frames. WebKit
// may still be seeking if the buffered tail barely covers a paused position.
const FRAME_MARGIN = 0.1;
const LEAD = 6;

function bufferedUntil(buffer: SourceBuffer, time: number) {
  const ranges = buffer.buffered;
  for (let i = 0; i < ranges.length; i++) {
    if (ranges.start(i) <= time + FRAME_MARGIN && ranges.end(i) > time)
      return ranges.end(i);
  }
  return 0;
}

function update(buffer: SourceBuffer, signal: AbortSignal, change: () => void) {
  return new Promise<void>((resolve, reject) => {
    function done(event: Event) {
      buffer.removeEventListener("updateend", done);
      buffer.removeEventListener("error", done);
      signal.removeEventListener("abort", done);
      if (event.type === "updateend") resolve();
      else reject(Error("Video buffer interrupted"));
    }
    signal.throwIfAborted();
    change();
    buffer.addEventListener("updateend", done);
    buffer.addEventListener("error", done);
    signal.addEventListener("abort", done);
  });
}

// Share one allowance across the parser reads for this playback target. A moving
// download is a hint to ask again, never evidence that a range is playable.
function playbackRecovery(
  position: number | undefined,
  progress: () => Promise<number | null>,
  mode: "opening" | "bounded" | "wait",
) {
  const controller = new AbortController();
  const { signal } = controller;
  let done: number | undefined;
  let attempts = 0;
  let stalled = 0;
  let observed = 0;
  let resume: (() => void) | undefined;

  // An outage can exceed both the range deadline and peer presence.
  // Park once on this file's progress. No clock or roster event can
  // establish that more bytes are available.
  function waitForDownload() {
    mode = "bounded";
    return new Promise<boolean>((resolve) => {
      function finish(retry: boolean) {
        resume = undefined;
        signal.removeEventListener("abort", cancel);
        resolve(retry);
      }
      function cancel() {
        finish(false);
      }
      signal.addEventListener("abort", cancel, { once: true });
      resume = () => {
        if (observed <= (done ?? 0)) return;
        done = observed;
        finish(true);
      };
      // A completion notification can race the status read above.
      resume();
    });
  }
  return {
    until: position === undefined ? Infinity : position + LEAD,
    get opening() {
      return mode === "opening";
    },
    activate() {
      if (mode === "opening") mode = "wait";
    },
    notifyProgress(chunks: number, available: boolean) {
      observed = available ? Infinity : Math.max(observed, chunks);
      resume?.();
    },
    cancel: () => controller.abort(),
    async retry(failures: number) {
      if (attempts >= (mode === "opening" ? 2 : 12)) return false;
      const attempt = attempts++;
      const latest = await progress().catch(() => 0);
      if (signal.aborted || latest === null) return false;
      const advanced = done !== undefined && latest > done;
      if (!advanced) {
        if (stalled >= 2)
          return mode === "wait" && done !== Infinity && waitForDownload();
        stalled++;
      }
      done = Math.max(done ?? 0, latest);
      // The target owns the budget, but only repeated failures of this
      // unread suffix should compound the delay. Fresh progress means
      // the competing download is draining its queue.
      const draining = advanced && mode !== "opening";
      const delay = Math.min(
        (draining ? 100 : 500) * 2 ** (mode === "opening" ? attempt : failures),
        draining ? 500 : 4000,
      );
      return new Promise<boolean>((resolve) => {
        const stop = scheduleRefreshDeadline(delay, () => {
          signal.removeEventListener("abort", cancel);
          resolve(true);
        });
        function cancel() {
          stop();
          resolve(false);
        }
        signal.addEventListener("abort", cancel, { once: true });
      });
    },
  };
}

// Each reader owns one serial append loop. Playback events wake the loop.
// A seek outside buffered media supersedes pending packets.
export function mediaSourceVideo(
  token: string,
  size: number,
  failed: (reason: "manual" | "route") => void,
  progress: () => Promise<number | null>,
  waitOnStall = false,
) {
  const source = new MediaSource();
  const controller = new AbortController();
  const { signal } = controller;
  const url = URL.createObjectURL(source);
  let seek: number | undefined = 0;
  let buffer: SourceBuffer | undefined;
  let position = 0;
  let playing = false;
  // A pause or new target can retire packet reads without closing the input.
  // Reaching the prefetch margin only ends recovery, not the packet itself.
  let generation = 0;
  // On macOS the first fragment can race the bulk transfer before play.
  // Share two retries across metadata and poster reads, without parking a
  // speculative reader on future download progress.
  let recovery = waitOnStall
    ? playbackRecovery(undefined, progress, "opening")
    : undefined;
  const input = videoInput(
    token,
    size,
    signal,
    () => {
      if (seek !== undefined && !recovery?.opening) return;
      // Ordinary playback can run out of buffered packets without a seek.
      // Bind prefetch and demand reads to the same active playback window.
      if (playing && waitOnStall && !recovery)
        recovery = playbackRecovery(undefined, progress, "wait");
      return recovery;
    },
    () => generation,
  );
  function endRecovery() {
    recovery?.cancel();
    recovery = undefined;
  }
  let wake: (() => void) | undefined;
  function waitForDemand() {
    return new Promise<void>((resolve) => {
      wake = resolve;
    });
  }
  async function pump() {
    const info = await describeVideo(input);
    signal.throwIfAborted();
    const target = source.addSourceBuffer(info.mime);
    buffer = target;
    source.duration = info.duration;
    let segments: ReturnType<typeof videoSegments> | undefined;
    try {
      while (!signal.aborted) {
        const to = seek;
        if (to !== undefined) {
          seek = undefined;
          await segments?.return(undefined);
          if (target.buffered.length) {
            await update(target, signal, () => target.remove(0, Infinity));
          }
          segments = videoSegments(
            info,
            to,
            () => !signal.aborted && seek === undefined,
          );
        }
        const end = bufferedUntil(target, position);
        if (end - position > (recovery?.opening ? FRAME_MARGIN : LEAD))
          endRecovery();
        if (!segments || end - position > (playing ? LEAD : FRAME_MARGIN)) {
          if (seek === undefined && !signal.aborted) await waitForDemand();
          continue;
        }
        if (
          target.buffered.length &&
          position - target.buffered.start(0) > 16
        ) {
          await update(target, signal, () => target.remove(0, position - 8));
        }
        if (seek !== undefined) continue;
        const started = generation;
        const next = await segments.next().catch(async (error: unknown) => {
          if (!(error instanceof RangeUnavailable) || started === generation)
            throw error;
          // Cancellation closes the generator. Wait for play or an explicit
          // seek before rebuilding it, leaving the paused frame in place.
          while (!playing && seek === undefined && !signal.aborted)
            await waitForDemand();
          seek ??= position;
        });
        if (signal.aborted) return;
        if (!next || seek !== undefined) continue;
        if (next.done) {
          segments = undefined;
          source.endOfStream();
          continue;
        }
        for (const part of next.value) {
          await update(target, signal, () =>
            target.appendBuffer(part as Uint8Array<ArrayBuffer>),
          );
        }
      }
    } finally {
      await segments?.return(undefined);
    }
  }
  source.addEventListener(
    "sourceopen",
    () => {
      void pump().catch((e) => {
        if (!signal.aborted)
          failed(e instanceof RangeUnavailable ? "route" : "manual");
      });
    },
    { signal, once: true },
  );
  return {
    url,
    notifyProgress(chunks: number, available: boolean) {
      recovery?.notifyProgress(chunks, available);
    },
    advance(clip: HTMLVideoElement, seeking = false) {
      position = clip.currentTime;
      if (buffer && playing && clip.paused) generation++;
      playing = !clip.paused;
      if (playing) recovery?.activate();
      if (recovery && (!playing || position >= recovery.until)) endRecovery();
      if (
        seeking &&
        (seek !== undefined || !buffer || !bufferedUntil(buffer, position))
      ) {
        if (buffer) generation++;
        endRecovery();
        seek = position;
        recovery = playing
          ? playbackRecovery(
              position,
              progress,
              waitOnStall ? "wait" : "bounded",
            )
          : undefined;
      }
      wake?.();
      wake = undefined;
    },
    close() {
      controller.abort();
      endRecovery();
      wake?.();
      input.dispose();
      URL.revokeObjectURL(url);
    },
  };
}
