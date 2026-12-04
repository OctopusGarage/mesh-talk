import { deliverPending, queueText, replies } from "./outbox.js";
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
  document.getElementById("deliver").hidden = !binding;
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

let recipient;
const compose = document.getElementById("compose");
const recipientForm = document.getElementById("recipient");
recipientForm.addEventListener("submit", async (event) => {
  event.preventDefault();
  recipient = undefined;
  compose.hidden = true;
  const result = document.getElementById("recipient-status");
  const input = document.getElementById("recipient-id");
  const button = recipientForm.querySelector("button");
  input.readOnly = button.disabled = true;
  result.textContent = "Checking device and account signatures…";
  try {
    const peer = await findRecipient(input.value.trim().toLowerCase());
    recipient = peer;
    await renderReplies(peer, false);
    compose.hidden = false;
    result.textContent = peer.name + " · Account " + peer.account;
  } catch (error) {
    result.textContent = error.message;
  } finally {
    input.readOnly = button.disabled = false;
  }
});

document.getElementById("recipient-id").addEventListener("input", () => {
  recipient = undefined;
  compose.hidden = true;
  document.getElementById("recipient-status").textContent = "";
});
compose.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!recipient) return;
  const target = recipient;
  const field = document.getElementById("message-text");
  const status = document.getElementById("send-status");
  const button = compose.querySelector("button");
  button.disabled = field.readOnly = true;
  try {
    await queueText(target, field.value);
    field.value = "";
    status.textContent = "Queued on this device for " + target.name + ".";
  } catch (error) {
    status.textContent = error.message;
  } finally {
    button.disabled = field.readOnly = false;
  }
});

document.getElementById("deliver").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  const status = document.getElementById("delivery-status");
  button.disabled = true;
  try {
    const count = await deliverPending();
    status.textContent = count
      ? "Recipient confirmed delivery of " + count + " message(s)."
      : "Outbox empty.";
  } catch (error) {
    status.textContent = "Pending messages saved. " + error.message;
  } finally {
    button.disabled = false;
  }
});

async function renderReplies(peer, refresh) {
  const messages = await replies(peer, refresh);
  if (recipient !== peer) return;
  document.getElementById("reply-list").replaceChildren(
    ...messages.map((text) => {
      const row = document.createElement("li");
      row.textContent = text;
      return row;
    }),
  );
}
document.getElementById("refresh").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  button.disabled = true;
  const target = recipient;
  try {
    await renderReplies(target, true);
  } catch (error) {
    document.getElementById("send-status").textContent = error.message;
  } finally {
    button.disabled = false;
  }
});
