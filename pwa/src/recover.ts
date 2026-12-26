// Network-only entry. Do not depend on the cached shell or open private stores.
if (navigator.standalone || matchMedia("(display-mode: standalone)").matches) {
  document.documentElement.dataset.installed = "";
  document.querySelector<HTMLMetaElement>('meta[name="viewport"]')!.content +=
    ",minimum-scale=1,maximum-scale=1,user-scalable=no";
  for (const kind of [
    "gesturestart",
    "gesturechange",
    "gestureend",
    "wheel",
    "keydown",
    "touchmove",
  ]) {
    document.addEventListener(
      kind,
      (event) => {
        if (kind === "touchmove" && (event as TouchEvent).touches.length < 2)
          return;
        if (
          event instanceof KeyboardEvent &&
          (event.isComposing ||
            event.altKey ||
            !["+", "=", "-", "0"].includes(event.key))
        )
          return;
        if (
          (event instanceof WheelEvent || event instanceof KeyboardEvent) &&
          !event.ctrlKey &&
          !event.metaKey
        )
          return;
        if (event.cancelable) event.preventDefault();
      },
      { passive: false },
    );
  }
}
const home = new URL("./", location.href).href;
let lang =
  navigator.languages?.find((code) => /^(zh|en)(-|$)/i.test(code)) ??
  navigator.language;
try {
  const choice = localStorage.getItem("mesh-talk.language");
  if (choice === "zh-Hans" || choice === "en") lang = choice;
} catch {}
const zh = /^zh/i.test(lang);
if (zh) {
  document.documentElement.lang = "zh-Hans";
  document.title = "Mesh Talk · 修复应用启动";
  for (const node of document.querySelectorAll<HTMLElement>("[data-zh]"))
    node.textContent = node.dataset.zh!;
}
const t: Translate = (en, cn) => (zh ? cn : en);
const button = document.querySelector<HTMLButtonElement>("#restore")!;
const feedback = document.getElementById("status")!;
button.disabled = false;
button.onclick = async () => {
  button.disabled = true;
  feedback.textContent = t("Checking app files…", "正在检查应用文件…");
  try {
    const registration = await navigator.serviceWorker.getRegistration(home);
    if (!registration || registration.scope !== home || !registration.active) {
      feedback.textContent = t(
        "No offline version found. Return to Mesh Talk while online.",
        "没有找到离线版本，请联网返回 Mesh Talk。",
      );
      return;
    }
    const worker = registration.active;
    const ok = await new Promise<boolean>((resolve, reject) => {
      const { port1, port2 } = new MessageChannel();
      function finish(result: boolean) {
        clearTimeout(timer);
        port1.close();
        resolve(result);
      }
      const timer = setTimeout(() => finish(false), 20000);
      port1.onmessage = (event) => finish(event.data === true);
      try {
        worker.postMessage("verify-and-repair", [port2]);
      } catch (error) {
        clearTimeout(timer);
        port1.close();
        reject(error);
      }
    });
    if (!ok || registration.active !== worker) {
      await registration.update();
      feedback.textContent = t(
        "Couldn’t restore this version. Close all Mesh Talk windows and reopen online to finish updating.",
        "此版本无法修复。请关闭所有 Mesh Talk 窗口并联网重开以完成更新。",
      );
      return;
    }
    feedback.textContent = t(
      "App files verified. You can return to Mesh Talk.",
      "应用文件已通过验证，可以返回 Mesh Talk。",
    );
    button.hidden = true;
    document.querySelector("a")!.focus();
  } catch {
    feedback.textContent = t(
      "Check your connection and try again. Your data has been kept.",
      "请检查网络后重试。你的数据仍保留在本机。",
    );
  } finally {
    button.disabled = false;
  }
};
