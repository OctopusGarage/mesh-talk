// Preview the existing directory without activating its observers, loading
// contacts, cloning rows or committing history until the gesture completes.
export function chatNavigation(
  choose: HTMLElement,
  dock: HTMLElement,
  chat: HTMLElement,
  available: () => boolean,
  back: () => void,
) {
  const main = chat.closest("main")!;
  const heading = main.querySelector("header")!;
  const reduced = matchMedia("(prefers-reduced-motion: reduce)");
  let edge:
    | {
        x: number;
        y: number;
        last: number;
        peak: number;
        at: number;
        speed: number;
      }
    | undefined;
  let moving: Animation[] = [];
  let distance = 0;
  let listTop = 0;
  let prior = false;

  function reset() {
    edge = undefined;
    for (const animation of moving) animation.cancel();
    moving = [];
    distance = 0;
    main.style.removeProperty("--edge-offset");
    if (!main.classList.contains("returning")) return;
    main.classList.remove("returning");
    for (const node of [choose, dock]) {
      node.hidden = true;
      node.inert = false;
    }
  }
  function remember(title?: string) {
    prior = !!title;
    listTop = choose.scrollTop;
    choose.dataset.caption = title ?? "";
  }
  function reveal() {
    if (main.classList.contains("returning")) return;
    main.classList.add("returning");
    for (const node of [choose, dock]) {
      node.inert = true;
      node.hidden = false;
    }
    choose.scrollTop = listTop;
  }
  function finish(commit: boolean) {
    edge = undefined;
    const go = () => {
      // history.back() commits asynchronously. Keep the last frame until
      // popstate or show() resets it, avoiding a flash of the original chat.
      if (commit && available()) back();
      else reset();
    };
    if (moving.length) return;
    if (reduced.matches || !prior || (!commit && !distance)) return go();
    reveal();
    const end = commit ? main.clientWidth : 0;
    const duration = Math.min(210, 85 + Math.abs(end - distance) * 0.36);
    moving = [chat, heading].map((node) =>
      node.animate(
        [{ translate: distance + "px" }, { translate: end + "px" }],
        { duration, easing: "cubic-bezier(.2,.7,.2,1)", fill: "forwards" },
      ),
    );
    const [slide] = moving;
    slide.onfinish = () => {
      if (moving[0] === slide) go();
    };
    slide.oncancel = () => {
      if (moving[0] === slide) reset();
    };
  }
  chat.addEventListener(
    "touchstart",
    (event) => {
      if (moving.length) return;
      reset();
      if (
        !document.documentElement.hasAttribute("data-standalone") ||
        event.touches.length !== 1 ||
        !available() ||
        (event.target instanceof Element &&
          event.target.closest("input,textarea,button,a,select,dialog"))
      )
        return;
      const { clientX: x, clientY: y } = event.touches[0];
      // The outer 16 pixels belong to the system.
      if (x >= 16 && x <= 40)
        edge = { x, y, last: x, peak: x, at: event.timeStamp, speed: 0 };
    },
    { passive: true },
  );
  chat.addEventListener(
    "touchmove",
    (event) => {
      if (!edge) return;
      const point = event.touches[0];
      if (
        !available() ||
        event.touches.length !== 1 ||
        Math.abs(point.clientY - edge.y) > 26 ||
        point.clientX < edge.peak - 12
      )
        return finish(false);
      const dx = point.clientX - edge.x;
      if (dx <= 6) return;
      const dt = event.timeStamp - edge.at;
      if (dt > 0) edge.speed = (point.clientX - edge.last) / dt;
      edge.at = event.timeStamp;
      edge.last = point.clientX;
      // Reversal is cumulative, even on high refresh rate displays.
      edge.peak = Math.max(edge.peak, point.clientX);
      if (prior && !reduced.matches) {
        reveal();
        distance = Math.min(main.clientWidth, dx);
        main.style.setProperty("--edge-offset", distance + "px");
      }
    },
    { passive: true },
  );
  chat.addEventListener("touchcancel", reset);
  chat.addEventListener("touchend", (event) => {
    if (!edge) return;
    const point = event.changedTouches[0];
    const dx = point && point.clientX - edge.x;
    const flick = event.timeStamp - edge.at < 90 && edge.speed > 0.55;
    finish(
      !!point &&
        !event.touches.length &&
        available() &&
        point.clientX >= edge.peak - 12 &&
        Math.abs(point.clientY - edge.y) < 26 &&
        (dx >= Math.min(140, main.clientWidth * 0.32) || (flick && dx > 64)),
    );
  });
  return { remember, reset, leave: () => finish(true) };
}
