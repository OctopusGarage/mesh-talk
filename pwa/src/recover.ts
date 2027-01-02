// Network-only entry. Do not depend on the cached shell or open private stores.
if (navigator.standalone || matchMedia("(display-mode: standalone)").matches) {
  document.documentElement.dataset.installed = "";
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
const back = document.querySelector("a")!;
const manual = new URL(location.href).searchParams.has("manual");
const lastReturn = "mesh-talk.recovery:" + home;
const unavailable = t(
  "Couldn’t download a complete version. Check your connection and try again.",
  "没能下载完整版本，请检查网络后重试。",
);
const timeout = t(
  "This is taking longer than expected. Stay online and try again.",
  "等待时间较长，请保持联网后重试。",
);

// A repair document is also a client of the broken version. Leaving it
// open can keep a fully installed replacement waiting indefinitely.
function askWorker(
  worker: ServiceWorker,
  action: "verify-and-repair" | "activate-alone",
) {
  return new Promise<boolean>((resolve, reject) => {
    const { port1, port2 } = new MessageChannel();
    const timer = setTimeout(
      () => finish(),
      action === "activate-alone" ? 10000 : 20000,
    );
    function finish(result?: boolean) {
      clearTimeout(timer);
      port1.close();
      if (result === undefined) reject(timeout);
      else resolve(result);
    }
    port1.onmessage = (event) => finish(event.data === true);
    try {
      worker.postMessage(action, [port2]);
    } catch {
      finish(false);
    }
  });
}

function waitForWorker(worker: ServiceWorker, active: boolean) {
  return new Promise<void>((resolve, reject) => {
    function check() {
      if (worker.state === "redundant") finish(unavailable);
      else if (
        active
          ? worker.state === "activated" &&
            navigator.serviceWorker.controller === worker
          : worker.state !== "installing"
      )
        finish();
    }
    function finish(error?: string) {
      clearTimeout(timer);
      worker.removeEventListener("statechange", check);
      navigator.serviceWorker.removeEventListener("controllerchange", check);
      if (error) reject(error);
      else resolve();
    }
    const timer = setTimeout(() => finish(timeout), active ? 10000 : 30000);
    worker.addEventListener("statechange", check);
    navigator.serviceWorker.addEventListener("controllerchange", check);
    check();
  });
}

async function replaceVersion(
  registration: ServiceWorkerRegistration,
  previous: ServiceWorker,
) {
  feedback.textContent = t("Finishing the update…", "正在完成更新…");
  if (
    !registration.waiting &&
    !registration.installing &&
    registration.active === previous
  ) {
    let timer: number | undefined;
    try {
      await Promise.race([
        registration.update(),
        new Promise<never>((_, reject) => {
          timer = setTimeout(() => reject(timeout), 20000);
        }),
      ]);
    } finally {
      clearTimeout(timer);
    }
  }
  const next =
    registration.waiting ?? registration.installing ?? registration.active;
  if (!next || next === previous) throw unavailable;
  await waitForWorker(next, false);
  if (next.state === "installed") {
    // A waiting version can outlive its cached files under storage pressure.
    if (!(await askWorker(next, "verify-and-repair"))) throw unavailable;
    // Reuse the app's multi-window guard. Never force another editor to reload.
    if (!(await askWorker(next, "activate-alone")))
      throw t(
        "Close other Mesh Talk tabs and app windows, then try again here.",
        "请关闭其他 Mesh Talk 标签页和应用窗口，再在此页重试。",
      );
  }
  await waitForWorker(next, true);
  if (
    registration.active !== next ||
    !(await askWorker(next, "verify-and-repair")) ||
    registration.active !== next ||
    navigator.serviceWorker.controller !== next
  )
    throw unavailable;
}

async function recover() {
  button.disabled = true;
  back.hidden = true;
  feedback.textContent = t("Checking app files…", "正在检查应用文件…");
  try {
    const registration = await navigator.serviceWorker?.getRegistration(home);
    if (!registration || registration.scope !== home || !registration.active) {
      feedback.textContent = t(
        "No offline version found. Return to Mesh Talk while online.",
        "没有找到离线版本，请联网返回 Mesh Talk。",
      );
      back.hidden = false;
      return;
    }
    const worker = registration.active;
    const ok = await askWorker(worker, "verify-and-repair").catch(() => false);
    if (!ok || registration.active !== worker) {
      await replaceVersion(registration, worker);
    }
    // The delayed launch link can also be opened for a slow, healthy
    // page. Keep the manual return in that case. Bound automatic returns
    // even if storage pressure immediately evicts the repaired entry.
    if (!manual || !ok || registration.active !== worker) {
      try {
        sessionStorage.setItem(lastReturn, String(Date.now()));
        location.replace(home);
        return;
      } catch {
        // With session storage blocked, keep the explicit return link.
      }
    }
    feedback.textContent = t(
      "App files verified. You can return to Mesh Talk.",
      "应用文件已通过验证，可以返回 Mesh Talk。",
    );
    button.hidden = true;
    back.hidden = false;
    back.focus();
  } catch (error) {
    feedback.textContent = typeof error === "string" ? error : unavailable;
    button.textContent = t("Try again", "重试");
  } finally {
    button.disabled = false;
  }
}
button.onclick = recover;
button.disabled = false;
if (!manual) {
  try {
    const returned = Number(sessionStorage.getItem(lastReturn));
    if (Date.now() - returned > 30000) void recover();
  } catch {
    // The button still works without session storage.
  }
}
