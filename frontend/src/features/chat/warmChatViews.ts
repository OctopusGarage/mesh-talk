import {
  isRefreshVisible,
  scheduleRefreshDeadline,
  subscribeRefreshActivation,
} from "@/lib/recoveryRefresh";
import {
  ScreenshotEditor,
  VoiceCaptureDialog,
  ForwardDialog,
} from "./chatViews";

interface Warmable {
  loaded(): boolean;
  warm(): Promise<void>;
}

// The first usable conversation earns a small, finite code-only warmup.
// Other dialogs wait for their own menu, pointer, keyboard or call event.
export function warmChatViews(
  views: readonly Warmable[] = [
    ScreenshotEditor,
    VoiceCaptureDialog,
    ForwardDialog,
  ],
) {
  const queue = views.filter((view) => !view.loaded());
  if (!queue.length) return;
  let retired = false;
  let busy = false;
  let cancel: (() => void) | undefined;
  const unsubscribe = subscribeRefreshActivation(schedule, {
    background: false,
  });
  function stop() {
    retired = true;
    cancel?.();
    unsubscribe();
  }
  function next() {
    cancel = undefined;
    if (retired || !isRefreshVisible()) return;
    const view = queue.shift();
    if (!view) return stop();
    busy = true;
    void view.warm().finally(() => {
      busy = false;
      schedule();
    });
  }
  function schedule() {
    if (retired || busy) return;
    if (!queue.length) return stop();
    if (!isRefreshVisible()) {
      cancel?.();
      cancel = undefined;
      return;
    }
    if (cancel) return;
    cancel = scheduleRefreshDeadline(350, () => {
      cancel = undefined;
      if (retired || !isRefreshVisible()) return;
      if (typeof window.requestIdleCallback === "function") {
        const id = window.requestIdleCallback(next);
        cancel = () => window.cancelIdleCallback(id);
      } else next();
    });
  }
  schedule();
  return stop;
}
