// Run before the first paint, independently of device key loading.
(() => {
  const root = document.documentElement;
  const viewport = document.querySelector('meta[name="viewport"]');
  const browserViewport = viewport.content;
  const mode = matchMedia("(display-mode: standalone)");
  let guards;
  function updateMode() {
    const installed = !!navigator.standalone || mode.matches;
    if (root.hasAttribute("data-standalone") === installed) return;
    root.toggleAttribute("data-standalone", installed);
    viewport.content = installed
      ? browserViewport + ",minimum-scale=1,maximum-scale=1,user-scalable=no"
      : browserViewport;
    guards?.abort();
    if (!installed) return;
    guards = new AbortController();
    const opts = { capture: true, passive: false, signal: guards.signal };
    const stop = (event) => {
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
  window.addEventListener("pageshow", updateMode);
  // Resolve the launch screen before the application module can fail.
  let locale =
    navigator.languages?.find((code) => /^(zh|en)(-|$)/i.test(code)) ??
    navigator.language;
  try {
    const saved = localStorage.getItem("mesh-talk.language");
    if (saved === "zh-Hans" || saved === "en") locale = saved;
    if (localStorage.getItem("mesh-talk.large-text") === "1")
      root.setAttribute("data-large-text", "");
  } catch {
    /* Browser storage can be unavailable before pairing. */
  }
  root.lang = /^zh/i.test(locale) ? "zh-Hans" : "en";
})();
