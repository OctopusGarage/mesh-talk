// Run before the first interactive view, independently of device key loading.
(() => {
  const root = document.documentElement;
  const mode = matchMedia("(display-mode: standalone)");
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
