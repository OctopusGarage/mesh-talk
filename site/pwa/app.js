import {
  deliverPending,
  queueText,
  replies,
  localPreference,
} from "./outbox.js";
import { checkOffice } from "./office.js";
import { federatedMailbox } from "./mailbox.js";
import { hex } from "./wire.js";
import { findRecipient } from "./recipient.js";
import { enroll } from "./enroll.js";
import { deviceId, loadDevice, savedBinding } from "./device.js";

async function prepareOfflineLaunch(deviceReady) {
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
    if (deviceReady) status.textContent = "Ready to open offline.";
  } catch {
    status.textContent =
      "Offline launch is unavailable in this browser session.";
  }
}
const identity = document.getElementById("device-id");
const pair = document.getElementById("pair");
const message = document.getElementById("pair-status");
let deviceReady = false;
try {
  const missing = [];
  if (!globalThis.indexedDB?.open) missing.push("IndexedDB");
  if (!navigator.locks?.request) missing.push("Web Locks");
  if (missing.length) {
    message.textContent =
      "This browser session blocks " +
      missing.join(" and ") +
      ". Mesh Talk needs both to save this device and exchange messages. Open this site in a browser session that supports both, then reload.";
  } else {
    identity.textContent = await deviceId(await loadDevice());
    deviceReady = true;
  }
} catch (error) {
  message.textContent =
    error.name === "NotSupportedError"
      ? "This browser lacks a required encryption feature. Use a browser with native Ed25519 and X25519 support to link this device."
      : "Device keys unavailable. Check browser storage and reload.";
}
if (!deviceReady) {
  identity.textContent = "Unavailable";
  pair.hidden = true;
  document.getElementById("pair-intro").hidden = true;
}
prepareOfflineLaunch(deviceReady);
async function showBinding() {
  const binding = await savedBinding();
  document.getElementById("recipient").hidden = !binding;
  document.getElementById("deliver").hidden = !binding;
  document.getElementById("office-settings").hidden = !binding;
  if (binding) message.textContent = "Linked via " + binding.gateway;
}
pair.addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!deviceReady) return;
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

pair.querySelector("button").disabled = !deviceReady;

let recipient;
let lastReplyCheck;
// Resume one bounded read on the route explicitly used for this conversation.
document.addEventListener("visibilitychange", () => {
  if (
    document.visibilityState === "visible" &&
    navigator.onLine &&
    lastReplyCheck?.peer === recipient &&
    recipient
  ) {
    lastReplyCheck.button.click();
  }
});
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
    await localPreference("last-recipient", peer);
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
    await renderReplies(target, false);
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
    if (recipient) await renderReplies(recipient, false);
    status.textContent = count
      ? "Recipient confirmed delivery of " + count + " message(s)."
      : "Outbox empty.";
  } catch (error) {
    status.textContent = "Pending messages saved. " + error.message;
  } finally {
    button.disabled = false;
  }
});

async function renderReplies(peer, refresh, office) {
  const messages = await replies(peer, refresh, office);
  if (recipient !== peer) return;
  document.getElementById("reply-list").replaceChildren(
    ...messages.map(({ text, label, own }) => {
      const row = document.createElement("li");
      const sender = document.createElement("small"),
        content = document.createElement("span");
      sender.textContent = label;
      content.textContent = text;
      if (own) row.className = "own";
      row.append(sender, content);
      return row;
    }),
  );
}
document.getElementById("refresh").addEventListener("click", async (event) => {
  const button = event.currentTarget;
  button.disabled = true;
  const target = recipient;
  lastReplyCheck = { peer: target, button };
  try {
    await renderReplies(target, true);
  } catch (error) {
    document.getElementById("send-status").textContent = error.message;
  } finally {
    button.disabled = false;
  }
});

const officeStatus = document.getElementById("office-status");
const urlField = document.getElementById("office-url"),
  keyField = document.getElementById("office-key");
const officePicker = document.getElementById("offices");
async function selectOffice(office) {
  lastReplyCheck = undefined;
  await navigator.locks.request("mesh-talk-pwa/office-settings", async () => {
    const list = (await localPreference("office-list")) ?? [];
    const next = [office, ...list.filter((o) => o.key !== office.key)].slice(
      0,
      8,
    );
    await localPreference("office-list", next);
    await localPreference("post-office", office);
    showOffices(next, office);
  });
}
function showOffices(list, office) {
  officePicker.replaceChildren(
    ...list.map((row) => new Option(row.url, row.key)),
  );
  officePicker.value = office.key;
  urlField.value = office.url;
  keyField.value = office.key;
  document.getElementById("office-picker").hidden = list.length < 2;
}
officePicker.addEventListener("change", async () => {
  const list = await localPreference("office-list");
  const office = list.find((row) => row.key === officePicker.value);
  if (office) await selectOffice(office);
});
document
  .getElementById("office-form")
  .addEventListener("submit", async (event) => {
    event.preventDefault();
    const office = { url: urlField.value.trim(), key: keyField.value.trim() };
    try {
      await checkOffice(office);
      await selectOffice(office);
      officeStatus.textContent = "Verified post office at " + office.url;
    } catch (error) {
      officeStatus.textContent = error.message;
    }
  });
for (const action of ["grant-info", "deposit", "pull-mail"]) {
  document.getElementById(action).addEventListener("click", async (event) => {
    const button = event.currentTarget;
    button.disabled = true;
    try {
      if (action === "grant-info") {
        if (!recipient) throw Error("Choose a verified recipient first");
        const binding = await savedBinding();
        const box = await federatedMailbox(await loadDevice(), recipient);
        const field = document.getElementById("grant-data");
        field.value = JSON.stringify({
          role: "device",
          account: hex(binding.certificate.account_ed25519_pub),
          device: hex(binding.certificate.device_ed25519_pub),
          certificate: hex(binding.certificate.signature),
          mailbox: hex(box.id),
        });
        field.hidden = false;
      } else {
        const office = await localPreference("post-office");
        if (!office) throw Error("Verify the post office first");
        if (action === "deposit") {
          const count = await deliverPending(office);
          if (recipient) await renderReplies(recipient, false);
          officeStatus.textContent =
            "Post office confirmed custody of " + count + " message(s).";
        } else {
          if (!recipient) throw Error("Choose a verified recipient first");
          lastReplyCheck = { peer: recipient, button };
          await renderReplies(recipient, true, office);
          officeStatus.textContent = "Post-office check complete.";
        }
      }
    } catch (error) {
      officeStatus.textContent = error.message;
    } finally {
      button.disabled = false;
    }
  });
}
if (deviceReady)
  try {
    await showBinding();
    const office = await localPreference("post-office");
    if (office) {
      showOffices((await localPreference("office-list")) ?? [office], office);
    }
    const peer = await localPreference("last-recipient");
    if (peer) {
      recipient = peer;
      document.getElementById("recipient-id").value = peer.device;
      document.getElementById("recipient-status").textContent =
        peer.name + " · Previously verified account " + peer.account;
      await renderReplies(peer, false);
      compose.hidden = false;
    }
  } catch {
    message.textContent = "Unable to read saved pairing or recipient.";
  }
