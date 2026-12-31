import { pairingPlatform } from "./connection.js";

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

// This retired fixture had a separate identity. Match both fields before
// cleaning an old installation. A similar hostname is not a retirement signal.
export function retiredOffice(office: { url: string; key: string }) {
  return office.key === "90c0c348b985bf89fc6a4162814631b0d108b410243b6513756dfcaae855c48e" &&
    new URL(office.url).origin === "https://mesh-talk-public-post-office-dev.kingson4wu.workers.dev";
}

export function sharedOffice(office: { url: string; key: string }) {
  const shared = hostedOffice(publicHome)!;
  return new URL(office.url).origin === shared.url && office.key === shared.key;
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
  const os = pairingPlatform();
  const platform = os === "ios" || os === "android" ? os : "desktop";
  const steps = tip.querySelectorAll<HTMLElement>("[data-platform]");
  const screenshots = platform === "desktop" && typeof createImageBitmap === "function";
  $("qr-image").hidden = !screenshots;
  $("scan").classList.toggle("primary", !screenshots);
  if (screenshots) $("paste-key").textContent = os === "macos" ? "⌘ V" : "Ctrl + V";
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
    $("install-label").textContent = platform === "desktop"
      ? t("Install on this computer", "安装到这台电脑")
      : t("Add to Home Screen first", "先添加到主屏幕");
    const site = home === developmentHome ? t("Preview PWA", "开发版 PWA") : location.host;
    $("site-choice").textContent = t(
      "If asked, choose “" + site + "”. Keep the code open until linked.",
      "如有站点选项，选「" + site + "」。配对完成前请勿关闭二维码窗口。",
    );
    $("pair-hint").textContent = screenshots
      ? t("On the same computer, paste a screenshot. For another computer, use the camera.",
          "同一台电脑直接粘贴截图。连接另一台电脑时，也能用摄像头扫码。")
      : platform === "ios" && !standalone
        ? t("For notifications, pair from the Home Screen. Pairing in Safari may need a second scan.",
            "需要通知时，请从主屏幕打开再配对。在浏览器里配对后可能需要重扫。")
        : t("Join your computer’s Wi-Fi. Scan once to stay linked.",
            "连接电脑所在的 Wi-Fi。配对一次，以后直接打开聊天。");
    if (screenshots) {
      const keys = os === "macos" ? "⌃ ⇧ ⌘ 4" : os === "windows" ? "Win + Shift + S" : "";
      $("scan-instruction").textContent = keys
        ? t("Capture the code with " + keys, "按 " + keys + " 截取二维码")
        : t("Capture the code and its white border", "截取二维码和周围白边");
    } else {
      $("scan-instruction").textContent = t("Scan and confirm the computer", "扫码后核对电脑地址");
    }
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
  return render;
}
