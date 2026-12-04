async function prepareOfflineLaunch() {
  const status = document.getElementById("offline-status");
  try {
    const registration = await navigator.serviceWorker.register("./sw.js");
    if (!registration.active && registration.installing) {
      const worker = registration.installing;
      const report = () => {
        if (worker.state === "redundant") status.textContent = "Offline setup failed. Reopen while online to retry.";
      };
      worker.addEventListener("statechange", report);
      report();
    }
    await navigator.serviceWorker.ready;
    status.textContent = "Ready to open offline.";
  } catch {
    status.textContent = "Offline launch is unavailable in this browser session.";
  }
}
prepareOfflineLaunch();
