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
  (id: "desktop-address"): HTMLTextAreaElement;
  (id: "public-link" | "desktop-code"): HTMLDetailsElement;
  (id: string): HTMLElement;
};

const developmentHome =
  "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev/mesh-talk/pwa/";
const publicHome = "https://octopusgarage.github.io/mesh-talk/pwa/";

// This URL is public and independent of the current installation, account and invitation.
export const desktopDownload = "https://octopusgarage.github.io/mesh-talk/?phone=1#download";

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

// Share only an explicit public destination. A cancelled share is not an error
// and a successful share does not say whether another device opened the URL.
function shareLink(
  $: Lookup, t: Translate, kind: "home" | "desktop",
  address: HTMLInputElement | HTMLTextAreaElement, url: string,
) {
  const status = $(kind === "home" ? "share-feedback" : "desktop-feedback");
  const share = $("share-" + kind);
  address.value = url;
  let attempt = 0;
  const fallback = () => {
    address.focus();
    address.select();
    status.textContent = t("Copy the selected link.", "请复制已选中的链接。");
  };
  $("copy-" + kind).onclick = async () => {
    const id = ++attempt;
    status.textContent = "";
    try {
      await navigator.clipboard.writeText(url);
      if (id === attempt) status.textContent = t("Link copied", "已复制链接");
    } catch {
      if (id === attempt) fallback();
    }
  };
  share.hidden = typeof navigator.share !== "function";
  share.onclick = async () => {
    const id = ++attempt;
    status.textContent = "";
    try {
      const title = kind === "home" ? document.title :
        t("Download Mesh Talk on your computer", "在电脑上下载 Mesh Talk");
      await navigator.share({ title, url });
    } catch (error) {
      if (id === attempt && !(error instanceof DOMException && error.name === "AbortError"))
        fallback();
    }
  };
  $("details").addEventListener("close", () => {
    attempt++;
    status.textContent = "";
  });
}

function publicCode(panel: HTMLDetailsElement, figure: HTMLElement, src: string, t: Translate) {
  const image = figure.querySelector("img")!;
  const error = panel.querySelector<HTMLElement>("[data-code-error]")!;
  image.onload = () => {
    error.hidden = true;
    figure.hidden = false;
  };
  image.onerror = () => {
    image.removeAttribute("src");
    figure.hidden = true;
    error.hidden = false;
    error.textContent = t("Code unavailable. Copy the link instead.", "暂时无法显示二维码，请复制链接。");
  };
  panel.addEventListener("toggle", () => {
    if (panel.open && !image.hasAttribute("src")) image.src = src;
  });
}

export function installControls($: Lookup, t: Translate) {
  const home = new URL("./", location.href).href;
  const prompt = $("install"),
    tip = $("install-tip"),
    feedback = $("install-feedback");
  shareLink($, t, "home", $("public-address"), home);
  shareLink($, t, "desktop", $("desktop-address"), desktopDownload);
  const code = home === developmentHome ? "./install-dev.svg" :
    home === publicHome ? "./install.svg" : undefined;
  if (code) publicCode($("public-link"), $("install-qr"), code, t);
  const downloadCode = $("desktop-code");
  publicCode(downloadCode, downloadCode.querySelector("figure")!, "./desktop.svg", t);
  // Only choose help copy here. Browser capability still owns installation.
  const os = pairingPlatform();
  const platform = os === "ios" || os === "android" ? os : "desktop";
  $("desktop-start").hidden = platform !== "desktop";
  $("desktop-start").querySelector("a")!.href = desktopDownload;
  $("get-desktop").hidden = platform === "desktop";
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
      ? t("Install the web app", "安装网页版")
      : t("Add to Home Screen first", "先添加到主屏幕");
    const site = home === developmentHome ? t("Preview PWA", "开发版 PWA") : location.host;
    const siteHelp = $("desktop-site");
    siteHelp.hidden = home === publicHome;
    siteHelp.textContent = home === developmentHome
      ? t("Using Mesh Talk Dev? Enable Preview PWA on the computer and select it before scanning.",
          "正在使用开发版。请在电脑上启用「开发版 PWA」，扫码前选择该站点。")
      : t("This site is self-hosted. Ask your administrator which desktop build and site to use.",
          "这是自托管站点。请向管理员确认适用的电脑版和受信任站点。");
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
        : t("For first setup, join the same network as your computer.",
            "首次连接需要电脑版。请让手机和电脑连接同一网络。");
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
  return render;
}
