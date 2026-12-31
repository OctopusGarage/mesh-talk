// Run before the first interactive view, independently of device key loading.
(() => {
  const root = document.documentElement;
  const mode = matchMedia("(display-mode: standalone)");
  // WebKit can deliver a pinch as a gesture instead of pointer events.
  // Leave single-finger scrolling, selection and keyboard shortcuts native.
  function keepScale(event: Event) {
    if (event.cancelable) event.preventDefault();
  }
  function maskSnapshot() {
    root.toggleAttribute(
      "data-suspended",
      document.hidden && root.hasAttribute("data-standalone"),
    );
  }
  function updateMode() {
    const installed = !!navigator.standalone || mode.matches;
    if (root.hasAttribute("data-standalone") === installed) return;
    if (installed) root.dataset.standalone = navigator.standalone ? "apple" : "";
    else delete root.dataset.standalone;
    for (const type of ["gesturestart", "gesturechange"]) {
      if (installed)
        document.addEventListener(type, keepScale, {
          capture: true,
          passive: false,
        });
      else document.removeEventListener(type, keepScale, true);
    }
    maskSnapshot();
  }
  updateMode();
  mode.addEventListener("change", updateMode);
  // A sheet can restore :focus-visible to a tapped trigger, especially
  // after selecting text. Preserve focus itself and restore keyboard cues
  // before the next key is handled. Never consume either event.
  document.addEventListener(
    "pointerdown",
    (event) => {
      if (event.isPrimary && !root.hasAttribute("data-pointer"))
        root.setAttribute("data-pointer", "");
    },
    { capture: true, passive: true },
  );
  document.addEventListener(
    "keydown",
    () => root.removeAttribute("data-pointer"),
    true,
  );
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
