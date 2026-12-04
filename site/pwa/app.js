import { findRecipient } from "./recipient.js";
import { enroll } from "./enroll.js";
import { deviceId, loadDevice, savedBinding } from "./device.js";

async function prepareOfflineLaunch() {
  const status = document.getElementById("offline-status");
  try {
    const registration = await navigator.serviceWorker.register("./sw.js");
    if (!registration.active && registration.installing) {
      const worker = registration.installing;
      const report = () => {
        if (worker.state === "redundant")
          status.textContent =
            "Offline setup failed. Reopen while online to retry.";
      };
      worker.addEventListener("statechange", report);
      report();
    }
    await navigator.serviceWorker.ready;
    status.textContent = "Ready to open offline.";
  } catch {
    status.textContent =
      "Offline launch is unavailable in this browser session.";
  }
}
prepareOfflineLaunch();

const identity = document.getElementById("device-id");
try {
  identity.textContent = await deviceId(await loadDevice());
} catch {
  identity.textContent =
    "Device keys unavailable. Check browser storage and Ed25519/X25519 support.";
}

const pair = document.getElementById("pair");
const message = document.getElementById("pair-status");
async function showBinding() {
  const binding = await savedBinding();
  document.getElementById("recipient").hidden = !binding;
  if (binding) message.textContent = "Linked via " + binding.gateway;
}
showBinding().catch(() => {
  message.textContent = "Unable to read saved pairing.";
});
pair.addEventListener("submit", async (event) => {
  event.preventDefault();
  const button = pair.querySelector("button");
  button.disabled = true;
  const field = document.getElementById("invitation");
  const invitation = field.value.trim();
  field.value = "";
  message.textContent = "Verifying invitation…";
  try {
    await enroll(invitation);
    await showBinding();
  } catch (error) {
    message.textContent = "Pairing failed. " + error.message;
  } finally {
    button.disabled = false;
  }
});

pair.querySelector("button").disabled = false;

const recipientForm = document.getElementById("recipient");
recipientForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  const result = document.getElementById("recipient-status");
  const input = document.getElementById("recipient-id");
  const button = recipientForm.querySelector("button");
  input.readOnly = button.disabled = true;
  result.textContent = "Checking device and account signatures…";
  try {
    const peer = await findRecipient(input.value.trim().toLowerCase());
    result.textContent = peer.name + " · Account " + peer.account;
  } catch (error) {
    result.textContent = error.message;
  } finally {
    input.readOnly = button.disabled = false;
  }
});
