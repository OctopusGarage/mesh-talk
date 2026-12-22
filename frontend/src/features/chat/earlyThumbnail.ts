import { chat } from "@/lib/api";
import { subscribeSyncInvalidation } from "@/lib/syncInvalidation";
import { captureChatOwnership } from "@/store/chat";

// Native playback shares four non-waiting permits with video. Keep one free
// for playback in this view. Disposed IPC still counts until it settles.
const waiting = new Set<() => void>();
let running = 0;
function drain() {
  while (running < 3 && waiting.size) {
    const next = waiting.values().next().value!;
    waiting.delete(next);
    next();
  }
}

/** One visible demand. No polling, disk cache or original-file fallback. */
export function requestEarlyThumbnail(
  file: string,
  publish: (url: string) => void,
) {
  const lease = captureChatOwnership();
  let disposed = false;
  let url: string | undefined;
  let attempts = 0;
  let inFlight = false;
  let recoveryPending = false;
  let retry: ReturnType<typeof setTimeout> | undefined;
  const current = () => !disposed && lease.current();

  const unsubscribe = subscribeSyncInvalidation((change) => {
    if (change.kind === "roster" && change.owner === lease.owner) recover();
  });
  window.addEventListener("online", recover);
  function stopListening() {
    unsubscribe();
    window.removeEventListener("online", recover);
    clearTimeout(retry);
  }
  function recover() {
    if (
      !current() ||
      url ||
      attempts >= 3 ||
      waiting.has(start) ||
      retry !== undefined
    )
      return;
    if (inFlight) {
      recoveryPending = true;
      return;
    }
    // Collapse roster bursts and let route discovery settle.
    retry = setTimeout(() => {
      retry = undefined;
      enqueue();
    }, 250 * attempts);
  }
  function enqueue() {
    if (!current()) return;
    if (waiting.size >= 24) return;
    waiting.add(start);
    drain();
  }
  function start() {
    if (!current()) return;
    running++;
    attempts++;
    inFlight = true;
    recoveryPending = false;
    if (attempts === 3) stopListening();
    void read();
  }
  async function read() {
    try {
      const bytes = await chat.earlyThumbnail(file);
      if (!current()) return;
      url = URL.createObjectURL(new Blob([bytes], { type: "image/png" }));
      stopListening();
      publish(url);
    } catch {
      // Optional peer capability. The normal transfer progresses independently.
      if (recoveryPending && current()) {
        inFlight = false;
        recover();
      }
    } finally {
      inFlight = false;
      running--;
      drain();
    }
  }
  enqueue();
  function cancel() {
    disposed = true;
    waiting.delete(start);
    stopListening();
    if (url) URL.revokeObjectURL(url);
  }
  return { cancel, recover };
}
