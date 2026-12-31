interface InstallPrompt extends Event {
  prompt(): Promise<void>;
  userChoice: Promise<{ outcome: "accepted" | "dismissed" }>;
}

declare global {
  interface WindowEventMap {
    beforeinstallprompt: InstallPrompt;
  }
}

type Lookup = {
  (id: "public-address"): HTMLInputElement;
  (id: "public-link"): HTMLDetailsElement;
  (id: string): HTMLElement;
};

const developmentHome =
  "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev/mesh-talk/pwa/";
const publicHome = "https://octopusgarage.github.io/mesh-talk/pwa/";

export const hostedHomes = Object.freeze([developmentHome, publicHome]);

// Keep raw browser hints local. Desktop-style iPad UAs are ambiguous and
// browser version strings may be frozen independently of the installed OS.
export function installationReport(
  ua = navigator.userAgent,
  build = document.querySelector<HTMLMetaElement>('meta[name="mesh-talk-build"]')
    ?.content,
) {
  const platform = /\biPhone\b/i.test(ua)
    ? "iphone"
    : /\biPad\b/i.test(ua)
      ? "ipad"
      : /\bAndroid\b/i.test(ua)
        ? "android"
        : "unknown";
  const match = /^(dev|stable)\/(\d+\.\d+\.\d+)$/.exec(build ?? "");
  return JSON.stringify({
    platform,
    systemVersion: null,
    channel: match?.[1] ?? "unknown",
    version: match?.[2] ?? null,
    client: "pwa",
  });
}

// Both hosted origins share one office. Self-hosted installations
// retain their own trust choices. Only the public verification key ships.
export function hostedOffice(home: string) {
  if (!hostedHomes.includes(home)) return;
  return {
    url: "https://mesh-talk-public-post-office.kingson4wu.workers.dev",
    key: "0293d9ff1c4e136a03663ca823e69f4537eca368763bf1629a38c60368de29ae",
  };
}

// Only share the public directory. Never forward search parameters, a private
// invitation fragment, contact data, or the current navigation state.
export function installControls($: Lookup, t: Translate) {
  const home = new URL("./", location.href).href;
  const prompt = $("install"),
    tip = $("install-tip"),
    feedback = $("install-feedback");
  const address = $("public-address");
  address.value = home;
  // Codes are public artwork. Never encode the current URL or a private fragment.
  const code = new Map([
    [
      developmentHome,
      "./install-dev.svg",
    ],
    [publicHome, "./install.svg"],
  ]).get(home);
  if (code) {
    const image = $("install-qr").querySelector("img")!;
    image.onload = () => {
      $("install-qr").hidden = false;
    };
    $("public-link").addEventListener("toggle", () => {
      if ($("public-link").open && !image.hasAttribute("src")) image.src = code;
    });
  }
  // Only choose help copy here. Browser capability still owns installation.
  const platform = /Android/i.test(navigator.userAgent)
    ? "android"
    : /iPhone|iPad|iPod/.test(navigator.userAgent) ||
        (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)
      ? "ios"
      : "desktop";
  const steps = tip.querySelectorAll<HTMLElement>("[data-platform]");
  if (platform === "desktop" && typeof createImageBitmap === "function") {
    const mac = /Mac/.test(navigator.platform);
    const capture = mac ? "⌃ ⇧ ⌘ 4" : /Win/.test(navigator.platform) ? "Win + Shift + S" : "";
    const paste = mac ? "⌘ V" : "Ctrl + V";
    $("qr-image").hidden = false;
    $("scan").classList.remove("primary");
    $("scan-instruction").textContent = t(
      `Leave the QR window open. Capture just the code${capture ? " (" + capture + ")" : ""}. Paste here with ${paste} and confirm within two minutes.`,
      `保持二维码窗口打开。${capture ? "按 " + capture + " " : ""}截取二维码，回到这里按 ${paste} 粘贴，2 分钟内确认连接。`,
    );
    $("install-tip").querySelector("summary")!.textContent = t(
      "Install Mesh Talk on this computer", "在这台电脑上安装 Mesh Talk",
    );
  }
  for (const step of steps) step.hidden = step.dataset.platform !== platform;
  $("all-platforms").onclick = () => {
    for (const step of steps) step.hidden = false;
    $("all-platforms").hidden = true;
  };
  let pending: InstallPrompt | undefined,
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
    feedback.textContent = "";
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
      if (!(error instanceof DOMException && error.name === "AbortError"))
        fallback();
    }
  };
}
