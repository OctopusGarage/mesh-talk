import type { LinkedAction } from "@/lib/api/calls";

// Map the rendered picture, excluding object-contain bars. getBoundingClientRect
// already includes scroll offset in the 1:1 viewer.
export function picturePoint(
  video: HTMLVideoElement,
  clientX: number,
  clientY: number,
) {
  const box = video.getBoundingClientRect();
  const scale = Math.min(
    box.width / video.videoWidth,
    box.height / video.videoHeight,
  );
  const w = video.videoWidth * scale,
    h = video.videoHeight * scale;
  const x = (clientX - box.left - (box.width - w) / 2) / w;
  const y = (clientY - box.top - (box.height - h) / 2) / h;
  return x >= 0 && x <= 1 && y >= 0 && y <= 1 ? { x, y } : null;
}

export function captureInput(
  video: HTMLVideoElement,
  send: (input: LinkedAction) => void,
  stop: () => void,
) {
  const events = new AbortController();
  const options = { signal: events.signal };
  let drag: number | undefined;
  let lastMove = -Infinity;
  function point(
    event: MouseEvent,
    action: "move" | "down" | "up" | "secondary" | "wheel",
    delta = 0,
  ) {
    const at = picturePoint(video, event.clientX, event.clientY);
    if (!at) return false;
    event.preventDefault();
    send({ kind: "point", action, ...at, delta });
    return true;
  }
  video.addEventListener(
    "pointerdown",
    (e) => {
      if (
        !e.isTrusted ||
        drag !== undefined ||
        !e.isPrimary ||
        ![0, 2].includes(e.button)
      )
        return;
      video.focus();
      if (point(e, e.button === 0 ? "down" : "secondary") && e.button === 0) {
        drag = e.pointerId;
        video.setPointerCapture(drag);
      }
    },
    options,
  );
  video.addEventListener(
    "pointermove",
    (e) => {
      if (!e.isTrusted || !e.isPrimary || e.timeStamp - lastMove < 16) return;
      lastMove = e.timeStamp;
      point(e, "move");
    },
    options,
  );
  video.addEventListener(
    "pointerup",
    (e) => {
      if (!e.isTrusted || e.pointerId !== drag) return;
      drag = undefined;
      if (!point(e, "up")) stop();
    },
    options,
  );
  const cancel = () => {
    if (drag !== undefined) stop();
  };
  video.addEventListener("lostpointercapture", cancel, options);
  video.addEventListener("pointercancel", cancel, options);
  window.addEventListener("blur", cancel, options);
  video.addEventListener("contextmenu", (e) => e.preventDefault(), options);
  video.addEventListener(
    "wheel",
    (e) => {
      if (!e.isTrusted || e.ctrlKey || drag !== undefined) return;
      const delta =
        e.deltaY *
        (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? video.clientHeight : 1);
      point(e, "wheel", Math.round(Math.max(-600, Math.min(600, delta))));
    },
    { ...options, passive: false },
  );
  video.addEventListener(
    "keydown",
    (e) => {
      if (!e.isTrusted || e.key === "Escape" || e.isComposing || e.altKey)
        return;
      const command = e.metaKey || e.ctrlKey;
      if (
        command
          ? e.shiftKey || !["a", "c", "v", "x", "z", "s"].includes(e.key)
          : [...e.key].length !== 1 &&
            ![
              "Enter",
              "Backspace",
              "Delete",
              "ArrowUp",
              "ArrowDown",
              "ArrowLeft",
              "ArrowRight",
            ].includes(e.key)
      )
        return;
      e.preventDefault();
      e.stopPropagation();
      send({ kind: "key", key: e.key, command });
    },
    options,
  );
  return () => events.abort();
}
