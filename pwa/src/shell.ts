// Run before the first interactive view, independently of device key loading.
(() => {
  const root = document.documentElement;
  const viewport = document.querySelector<HTMLMetaElement>(
    'meta[name="viewport"]',
  )!;
  const browserViewport = viewport.content;
  const mode = matchMedia("(display-mode: standalone)");
  let guards: AbortController | undefined;
  function maskSnapshot() {
    root.toggleAttribute(
      "data-suspended",
      document.hidden && root.hasAttribute("data-standalone"),
    );
  }
  function updateMode() {
    const installed = !!navigator.standalone || mode.matches;
    if (root.hasAttribute("data-standalone") === installed) return;
    root.toggleAttribute("data-standalone", installed);
    maskSnapshot();
    viewport.content = installed
      ? browserViewport + ",minimum-scale=1,maximum-scale=1,user-scalable=no"
      : browserViewport;
    guards?.abort();
    if (!installed) return;
    guards = new AbortController();
    const opts = { capture: true, passive: false, signal: guards.signal };
    const stop = (event: Event) => {
      if (event.cancelable) event.preventDefault();
    };
    for (const type of ["gesturestart", "gesturechange", "gestureend"])
      document.addEventListener(type, stop, opts);
    document.addEventListener(
      "touchmove",
      (event) => {
        if (event.touches.length > 1) stop(event);
      },
      opts,
    );
    document.addEventListener(
      "wheel",
      (event) => {
        if (event.ctrlKey || event.metaKey) stop(event);
      },
      opts,
    );
    document.addEventListener(
      "keydown",
      (event) => {
        if (
          (event.ctrlKey || event.metaKey) &&
          !event.isComposing &&
          !event.altKey &&
          (["+", "=", "-", "0"].includes(event.key) ||
            ["NumpadAdd", "NumpadSubtract", "Numpad0"].includes(event.code))
        )
          stop(event);
      },
      opts,
    );
  }
  updateMode();
  mode.addEventListener("change", updateMode);
  // This can mask a snapshot taken after visibilitychange. iOS owns the
  // timing of earlier snapshots. A return must never replay the cover.
  document.addEventListener("visibilitychange", maskSnapshot);
  window.addEventListener("pageshow", () => {
    updateMode();
    maskSnapshot();
  });
  // Resolve the launch screen before the application module can fail.
  let locale =
    navigator.languages?.find((code) => /^(zh|en)(-|$)/i.test(code)) ??
    navigator.language;
  try {
    const saved = localStorage.getItem("mesh-talk.language");
    if (saved === "zh-Hans" || saved === "en") locale = saved;
  } catch {
    /* Browser storage can be unavailable before pairing. */
  }
  root.lang = /^zh/i.test(locale) ? "zh-Hans" : "en";
})();
