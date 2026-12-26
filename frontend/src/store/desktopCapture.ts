import { desktops, linkedInput, type LinkedLimits } from "@/lib/api/calls";

// Only a track created from the authorized native frame source can supply
// monitor geometry without picker metadata. Never trust a remote label.
export const nativeScreens = new WeakMap<
  MediaStreamTrack,
  { width: number; height: number }
>();

export async function captureDesktop(
  owner: string,
  peer: string,
  index: number,
  minutes: LinkedLimits["visitMinutes"],
  signal: AbortSignal,
  stop: () => void,
) {
  const watch = await linkedInput.watch(owner, stop, {
    windowHours: 0,
    visitMinutes: minutes,
  });
  let token: string | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let track: MediaStreamTrack | undefined;
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    clearTimeout(timer);
    track?.stop();
    if (token) void linkedInput.end(token);
    watch.release();
    signal.removeEventListener("abort", close);
  };
  signal.addEventListener("abort", close, { once: true });
  try {
    signal.throwIfAborted();
    const opened = await desktops.open(owner, peer, watch.generation, index);
    token = opened.token;
    if (closed) {
      void linkedInput.end(token);
      throw new Error("Retired");
    }
    const canvas = document.createElement("canvas");
    const scale = Math.min(1, 1920 / Math.max(opened.width, opened.height));
    canvas.width = Math.round(opened.width * scale);
    canvas.height = Math.round(opened.height * scale);
    const ctx = canvas.getContext("2d", { alpha: false });
    if (!ctx) throw new Error("Canvas unavailable");
    const draw = async () => {
      const bytes = await desktops.frame(opened.token);
      if (closed) return;
      const bitmap = await createImageBitmap(new Blob([bytes]));
      try {
        if (!closed) ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      } finally {
        bitmap.close();
      }
      if (!closed)
        timer = setTimeout(
          () =>
            void draw().catch(() => {
              if (!closed) stop();
            }),
          125,
        );
    };
    await draw();
    signal.throwIfAborted();
    track = canvas.captureStream(8).getVideoTracks()[0];
    if (!track) throw new Error("Canvas capture unavailable");
    nativeScreens.set(track, { width: opened.width, height: opened.height });
    track.onended = track.onmute = stop;
    return { track, token, count: opened.count };
  } catch (error) {
    close();
    throw error;
  }
}
