// Executed only by the native-icon-eval example inside the real application webview.
(async () => {
  const { invoke } = window.__TAURI_INTERNALS__;
  const check = (condition, message) => {
    if (!condition) throw new Error(message);
  };
  const get = () => invoke("get_app_icon_theme");
  // The Ready handler can still own EDIT while it restores the previous selection.
  const change = async (command, args) => {
    const deadline = performance.now() + 10000;
    for (;;) {
      try {
        return await invoke(command, args);
      } catch (error) {
        if (String(error) !== "An app icon change is already in progress" || performance.now() >= deadline) throw error;
        await new Promise((resolve) => setTimeout(resolve, 50));
      }
    }
  };
  const select = (preset) => change("set_default_app_icon", { preset });
  const theme = (value) => change("set_app_icon_theme", { theme: value, shortcut: false });
  let result = "passed";
  try {
    const previous = await get();
    if (PHASE_LITERAL === "select") {
      check(previous.defaultPreset === "classic" && !previous.customized, "unexpected initial theme");
      const aurora = await select("aurora");
      check(aurora.defaultPreset === "aurora" && aurora.desktop === null && aurora.brand === null && !aurora.warning, "preset was not applied");
      const custom = await theme({ desktop: CUSTOM_PNG_LITERAL, brandText: "Native icon fixture" });
      check(custom.customized && custom.desktop && !custom.warning, "custom Dock artwork was not applied");
    } else {
      check(previous.customized && previous.defaultPreset === "aurora" && previous.brandText === "Native icon fixture", "saved theme missing after relaunch");
      const graphite = await select("graphite");
      check(graphite.defaultPreset === "graphite" && graphite.desktop === previous.desktop, "preset replaced custom artwork");
      const cleared = await theme({});
      check(!cleared.customized && !cleared.warning && cleared.desktop === null && cleared.brand === null && cleared.defaultPreset === "graphite", "reset failed to restore preset");
    }
  } catch (error) {
    result = String(error);
  }
  await invoke("plugin:event|emit", { event: "icon-eval-result", payload: result });
})();
