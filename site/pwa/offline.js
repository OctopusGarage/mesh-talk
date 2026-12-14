function inspect(worker, repair) {
  return new Promise((resolve) => {
    const { port1, port2 } = new MessageChannel();
    const done = (ok) => {
      clearTimeout(timer);
      port1.close();
      resolve(ok);
    };
    const timer = setTimeout(() => done(false), repair ? 20000 : 4000);
    port1.onmessage = (event) => done(event.data === true);
    worker.postMessage(repair ? "repair-shell" : "check-shell", [port2]);
  });
}

export async function prepareOfflineLaunch($, t, deviceReady) {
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
    const registration = await navigator.serviceWorker.register("./sw.js");
    function watch() {
      const worker = registration.installing || registration.waiting;
      if (!worker) return;
      function report() {
        if (worker.state === "redundant") {
          if (!registration.active) fail();
          else
            update.textContent = t(
              "Update failed. Your current version is still available.",
              "更新失败，仍可使用当前版本。",
            );
        } else if (worker.state === "installed" && registration.active) {
          update.textContent = t(
            "Update ready. Finish drafts, close all Mesh Talk windows and reopen.",
            "更新已就绪。请先处理草稿，关闭所有 Mesh Talk 窗口后重新打开。",
          );
        }
      }
      worker.addEventListener("statechange", report);
      report();
    }
    registration.onupdatefound = watch;
    watch();
    let busy = false;
    async function check(repairing = false) {
      if (busy || !registration.active) return;
      busy = repair.disabled = true;
      try {
        status.textContent = repairing
          ? t("Repairing offline launch…", "正在修复离线启动…")
          : t("Checking offline launch…", "正在检查离线启动…");
        if (await inspect(registration.active, repairing)) {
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
      registration.active ? check(true) : location.reload();
    $("settings").addEventListener("click", () => check());
    $("forwarding").addEventListener("click", () => check());
    await navigator.serviceWorker.ready;
    await check();
  } catch {
    fail();
    repair.onclick = () => location.reload();
  }
}
