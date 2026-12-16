// Only share the public directory. Never forward search parameters, a private
// invitation fragment, contact data, or the current navigation state.
export function installControls($, t) {
  const home = new URL("./", location.href).href;
  const prompt = $("install"),
    tip = $("install-tip"),
    feedback = $("install-feedback");
  const address = $("public-address");
  address.value = home;
  // Only choose help copy here. Browser capability still owns installation.
  const platform = /Android/i.test(navigator.userAgent)
    ? "android"
    : /iPhone|iPad|iPod/.test(navigator.userAgent) ||
        (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
      ? "ios"
      : "desktop";
  const steps = tip.querySelectorAll("[data-platform]");
  for (const step of steps) step.hidden = step.dataset.platform !== platform;
  $("all-platforms").onclick = () => {
    for (const step of steps) step.hidden = false;
    $("all-platforms").hidden = true;
  };
  let pending,
    installed = false;
  function render() {
    const standalone = document.documentElement.hasAttribute("data-standalone");
    tip.hidden = standalone;
    $("standalone-tip").hidden = !standalone;
    prompt.hidden = standalone || installed || !pending;
  }
  render();
  matchMedia("(display-mode: standalone)").addEventListener("change", render);
  window.addEventListener("pageshow", render);
  window.addEventListener("beforeinstallprompt", (event) => {
    event.preventDefault();
    pending = event;
    render();
  });
  window.addEventListener("appinstalled", () => {
    installed = true;
    pending = undefined;
    feedback.textContent = t(
      "Open the installed app to link.",
      "请从应用图标打开后配对。",
    );
    render();
  });
  prompt.onclick = async () => {
    const event = pending;
    if (!event) return;
    pending = undefined;
    prompt.hidden = true;
    try {
      await event.prompt();
      const { outcome } = await event.userChoice;
      if (outcome === "accepted")
        feedback.textContent = t(
          "Open the installed app to link.",
          "请从应用图标打开后配对。",
        );
    } catch {
      feedback.textContent = t(
        "Use the browser menu to install.",
        "请从浏览器菜单安装。",
      );
    }
  };
  const status = $("share-feedback");
  function fallback() {
    address.focus();
    address.select();
    status.textContent = t(
      "Copy the selected app link.",
      "请复制已选中的应用链接。",
    );
  }
  $("copy-home").onclick = async () => {
    try {
      await navigator.clipboard.writeText(home);
      status.textContent = t("Link copied", "已复制链接");
    } catch {
      fallback();
    }
  };
  $("share-home").hidden = typeof navigator.share !== "function";
  $("share-home").onclick = async () => {
    status.textContent = "";
    try {
      await navigator.share({ title: document.title, url: home });
    } catch (error) {
      if (error.name !== "AbortError") fallback();
    }
  };
}
