interface Lookup {
  (
    id: "repair" | "apply-update" | "check-update" | "upgrade",
  ): HTMLButtonElement;
  (id: "details"): HTMLDialogElement;
  (id: string): HTMLElement;
}
interface CanReload {
  (): boolean;
  (prepare: true): boolean | Promise<boolean>;
}

function ask(
  worker: ServiceWorker,
  action: "activate-alone" | "build" | "repair-shell" | "check-shell",
) {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    const done = (ok: unknown) => {
      clearTimeout(timer);
      port1.close();
      resolve(ok);
    };
    const timer = setTimeout(
      () => done(false),
      action === "repair-shell" ? 20000 : 4000,
    );
    port1.onmessage = (event) => done(event.data);
    worker.postMessage(action, [port2]);
  });
}

export async function prepareOfflineLaunch(
  $: Lookup,
  t: Translate,
  deviceReady: boolean,
  canReload: CanReload,
) {
  const status = $("offline-status"),
    repair = $("repair"),
    update = $("update-status");
  const fail = () => {
    status.textContent = t(
      "Offline setup failed. Reopen while online to retry.",
      "离线设置失败，请联网后重新打开。",
    );
    repair.hidden = false;
  };
  if (!navigator.serviceWorker) {
    status.textContent = t(
      "Offline launch is unavailable in this browser session.",
      "当前浏览器不支持离线启动。",
    );
    return;
  }
  try {
    const register = () =>
      navigator.serviceWorker.register("./sw.js", { updateViaCache: "none" });
    // WebKit can leave register() pending across a network change even
    // when the installed worker is responding. Read that worker locally.
    const current = navigator.serviceWorker.controller;
    const installed = current && (await navigator.serviceWorker.getRegistration());
    let registration =
      installed?.scope === new URL("./", location.href).href &&
      installed.active === current &&
      current?.scriptURL === new URL("./sw.js", location.href).href &&
      installed.updateViaCache === "none"
        ? installed
        : await register();
    const apply = $("apply-update"),
      checkUpdate = $("check-update");
    const banner = $("update-banner"),
      note = $("update-note");
    let dismissed: ServiceWorker | null | undefined,
      offered: ServiceWorker | null,
      deadline = 0,
      periodic: number | undefined;
    $("later").onclick = () => {
      dismissed = offered;
      banner.hidden = true;
    };
    $("upgrade").onclick = () => apply.click();
    const ready = () => {
      offered = registration.waiting ?? registration.installing;
      if (offered && offered !== dismissed) {
        banner.hidden = false;
        note.textContent = t("Update ready", "发现新版本");
      }
      apply.hidden = false;
      update.textContent = t(
        "Update ready. Your saved messages will stay on this device.",
        "新版本已就绪。已保存的消息会保留在本机。",
      );
    };
    function watch() {
      const worker = registration.installing || registration.waiting;
      if (!worker) return;
      const report = () => {
        if (worker.state === "redundant") {
          if (!registration.active) fail();
          else
            update.textContent = t(
              "Update failed. Your current version is still available.",
              "更新失败，仍可使用当前版本。",
            );
        } else if (worker.state === "installed" && registration.active) ready();
      };
      worker.addEventListener("statechange", report);
      report();
    }
    function observe(next: ServiceWorkerRegistration) {
      if (registration.onupdatefound === watch) {
        if (next === registration) return;
        registration.onupdatefound = null;
      }
      registration = next;
      registration.onupdatefound = watch;
      watch();
    }
    observe(registration);
    checkUpdate.hidden = false;
    checkUpdate.onclick = async () => {
      checkUpdate.disabled = true;
      update.textContent = t("Checking for updates…", "正在检查更新…");
      try {
        // A failed first install can discard the registration itself.
        // Updating that detached object cannot produce an active worker.
        if (!registration.active && !registration.waiting) {
          if (!registration.installing) observe(await register());
          update.textContent = "";
          return;
        }
        await registration.update();
        if (registration.waiting) ready();
        else if (!registration.installing)
          update.textContent = t("Up to date.", "已是最新版本。");
      } catch {
        update.textContent = t(
          "Could not check. Reconnect and try again.",
          "检查失败，请联网后重试。",
        );
      } finally {
        checkUpdate.disabled = false;
      }
    };
    function resume(event?: Event) {
      clearTimeout(periodic);
      if (document.hidden || !navigator.onLine) return;
      // Limit a fresh install retry to a foreground event or user action.
      if (!event && !registration.active && !registration.installing) return;
      if (registration.waiting) {
        ready();
        return;
      }
      if (
        !registration.installing &&
        !checkUpdate.disabled &&
        !apply.disabled &&
        (event?.type === "online" || Date.now() >= deadline)
      ) {
        deadline = Date.now() + 60000;
        checkUpdate.click();
      }
      periodic = setTimeout(resume, 30 * 60000);
    }
    for (const name of ["pageshow", "focus", "online"])
      window.addEventListener(name, resume);
    document.addEventListener("visibilitychange", resume);
    resume();
    apply.onclick = async () => {
      const worker = registration.waiting;
      if (!worker) return checkUpdate.click();
      apply.disabled = $("upgrade").disabled = true;
      let timer: number | undefined;
      function finish() {
        clearTimeout(timer);
        navigator.serviceWorker.removeEventListener(
          "controllerchange",
          changed,
        );
        $("upgrade").disabled = apply.disabled = false;
        queueMicrotask(() => {
          if (!banner.hidden && !$("details").open)
            note.textContent = update.textContent;
        });
      }
      function changed() {
        if (navigator.serviceWorker.controller !== worker) return;
        finish();
        if (canReload()) location.reload();
        else
          update.textContent = t(
            "Reopen after saving your work.",
            "请保存当前内容后重新打开。",
          );
      }
      try {
        if (!(await canReload(true))) {
          update.textContent = t(
            "Finish editing or sending before updating.",
            "请先完成编辑或发送，再更新。",
          );
          return finish();
        }
        navigator.serviceWorker.addEventListener("controllerchange", changed);
        if (!(await ask(worker, "activate-alone"))) {
          update.textContent = t(
            "Close other Mesh Talk windows and try again.",
            "请先关闭其他 Mesh Talk 窗口，再重试。",
          );
          return finish();
        }
        if (apply.disabled) {
          timer = setTimeout(() => {
            finish();
            update.textContent = t(
              "Reopen to finish updating.",
              "请重新打开以完成更新。",
            );
          }, 10000);
          changed();
        }
      } catch {
        finish();
        update.textContent = t(
          "Reopen to retry the update.",
          "请重新打开以重试更新。",
        );
      }
    };
    let busy = false;
    async function check(repairing = false) {
      if (busy || !registration.active) return;
      busy = repair.disabled = true;
      try {
        status.textContent = repairing
          ? t("Repairing offline launch…", "正在修复离线启动…")
          : t("Checking offline launch…", "正在检查离线启动…");
        if (
          await ask(
            registration.active,
            repairing ? "repair-shell" : "check-shell",
          )
        ) {
          status.textContent = deviceReady
            ? t("Ready to open offline.", "可离线打开。")
            : t(
                "App files saved. Device access is unavailable.",
                "应用已缓存，设备身份暂不可用。",
              );
          repair.hidden = true;
        } else fail();
      } catch {
        fail();
      } finally {
        busy = repair.disabled = false;
      }
    }
    repair.onclick = () =>
      registration.active ? check(true) : checkUpdate.click();
    $("details").addEventListener("check-offline", () => check());
    if (!registration.active) observe(await navigator.serviceWorker.ready);
    if (!registration.active) return fail();
    const build = await ask(registration.active, "build");
    if (typeof build === "string")
      $("settings-build").textContent = $("app-build").textContent =
        t("Build ", "版本 ") + build;
    $("details").addEventListener("language-changed", () => {
      if (typeof build === "string")
        $("settings-build").textContent = $("app-build").textContent =
          t("Build ", "版本 ") + build;
      if (registration.waiting) ready();
      else if (!registration.installing) update.textContent = "";
      if (!busy) void check();
    });
    await check();
  } catch {
    fail();
    repair.onclick = () => location.reload();
  }
}
