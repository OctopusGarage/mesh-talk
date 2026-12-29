import {
  describeVideo,
  RangeUnavailable,
  videoInput,
  videoSegments,
} from "./linuxVideoSegments";

function bufferedUntil(buffer: SourceBuffer, time: number) {
  const ranges = buffer.buffered;
  for (let i = 0; i < ranges.length; i++) {
    if (ranges.start(i) <= time + 0.1 && ranges.end(i) > time)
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

// Each reader owns one serial append loop. Playback events wake the loop.
// A seek outside buffered media supersedes pending packets.
export function linuxVideo(
  token: string,
  size: number,
  failed: (reason: "manual" | "route") => void,
) {
  const source = new MediaSource();
  const controller = new AbortController();
  const { signal } = controller;
  const input = videoInput(token, size, signal);
  const url = URL.createObjectURL(source);
  let seek: number | undefined = 0;
  let buffer: SourceBuffer | undefined;
  let position = 0;
  let playing = false;
  let wake: (() => void) | undefined;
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
        if (!segments || (end && (!playing || end - position > 6))) {
          if (seek === undefined && !signal.aborted)
            await new Promise<void>((resolve) => {
              wake = resolve;
            });
          continue;
        }
        if (
          target.buffered.length &&
          position - target.buffered.start(0) > 16
        ) {
          await update(target, signal, () => target.remove(0, position - 8));
        }
        const next = await segments.next();
        if (signal.aborted) return;
        if (seek !== undefined) continue;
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
    advance(clip: HTMLVideoElement, seeking = false) {
      position = clip.currentTime;
      playing = !clip.paused;
      if (
        seeking &&
        (seek !== undefined || !buffer || !bufferedUntil(buffer, position))
      )
        seek = position;
      wake?.();
      wake = undefined;
    },
    close() {
      controller.abort();
      wake?.();
      input.dispose();
      URL.revokeObjectURL(url);
    },
  };
}
