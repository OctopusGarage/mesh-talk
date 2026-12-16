import { openDatabase } from "./device.js";
import { hex, unhex, utf8 } from "./wire.js";
const lockName = "mesh-talk/privacy";
const marker = "app-lock-v1";
const random = () => crypto.getRandomValues(new Uint8Array(32));
const read = (req) =>
  new Promise((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
let unlocked;
export function unlockKey(record) {
  if (!record?.locked) return record;
  if (unlocked?.id !== record.locked) throw Error("Locked");
  return unlocked.key;
}
async function derive(config) {
  const assertion = await navigator.credentials.get({
    publicKey: {
      challenge: random(),
      allowCredentials: [{ type: "public-key", id: config.credential }],
      userVerification: "required",
      timeout: 60000,
      extensions: { prf: { eval: { first: config.salt } } },
    },
  });
  const material = assertion.getClientExtensionResults().prf?.results?.first;
  if (!material) throw Error("PRF");
  const key = await crypto.subtle.importKey("raw", material, "AES-GCM", false, [
    "encrypt",
    "decrypt",
  ]);
  new Uint8Array(material).fill(0);
  if (config.check) {
    const plaintext = await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: config.iv },
      key,
      config.check,
    );
    if (hex(new Uint8Array(plaintext)) !== config.id)
      throw Error("Wrong passkey");
  }
  return key;
}
// Run only on a maintenance launch before any chat writer starts, with
// exclusive access. One transaction publishes the whole rotation or nothing.
async function rotate(db, config) {
  const store = "identity",
    name = "message-storage-key";
  const prior = await read(db.transaction(store).objectStore(store).get(name));
  let old = prior,
    next,
    record;
  if (config) {
    old = await derive(config);
    next = await crypto.subtle.generateKey(
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"],
    );
    config = null;
    record = next;
  } else {
    const credential = await navigator.credentials.create({
      publicKey: {
        rp: { name: "Mesh Talk" },
        user: {
          id: random(),
          name: "Mesh Talk local",
          displayName: "Mesh Talk",
        },
        challenge: random(),
        pubKeyCredParams: [{ type: "public-key", alg: -7 }],
        authenticatorSelection: {
          userVerification: "required",
          authenticatorAttachment: "platform",
        },
        extensions: { prf: {} },
        timeout: 60000,
      },
    });
    if (!credential.getClientExtensionResults().prf?.enabled)
      throw Error("PRF");
    config = {
      id: hex(random()),
      salt: random(),
      credential: credential.rawId,
      iv: random().slice(0, 12),
    };
    next = await derive(config);
    config.check = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: config.iv },
      next,
      unhex(config.id, 32),
    );
    await derive(config);
    record = { locked: config.id };
  }
  const names = [...db.objectStoreNames];
  const changes = [];
  let total = 0;
  for (const table of names) {
    const keys = await read(
      db.transaction(table).objectStore(table).getAllKeys(undefined, 8193),
    );
    if (keys.length > 8192) throw Error("Capacity");
    for (const id of keys) {
      const value = await read(
        db.transaction(table).objectStore(table).get(id),
      );
      const field = table === "outbox" ? value.draft : value;
      if (!field?.encrypted) continue;
      total += field.encrypted.byteLength;
      if (total > 32 * 1024 * 1024) throw Error("Capacity");
      const additionalData = utf8(id);
      const bytes = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: field.iv, additionalData },
        old,
        field.encrypted,
      );
      field.iv = random().slice(0, 12);
      field.encrypted = await crypto.subtle.encrypt(
        { name: "AES-GCM", iv: field.iv, additionalData },
        next,
        bytes,
      );
      new Uint8Array(bytes).fill(0);
      changes.push({ table, id, value });
    }
  }
  await new Promise((resolve, reject) => {
    const tx = db.transaction(names, "readwrite");
    tx.oncomplete = resolve;
    tx.onabort = () => reject(tx.error);
    try {
      for (const { table, id, value } of changes) {
        const s = tx.objectStore(table);
        if (s.keyPath === null) s.put(value, id);
        else s.put(value);
      }
      tx.objectStore(store).put(record, name);
      if (config) tx.objectStore(store).put(config, marker);
      else tx.objectStore(store).delete(marker);
    } catch (e) {
      tx.abort();
      reject(e);
    }
  });
}
export async function privacy(t) {
  const button = document.getElementById("app-lock");
  const dialog = document.getElementById("privacy-gate");
  const prompt = document.getElementById("privacy-action");
  const hint = document.getElementById("privacy-status");
  const cancel = document.getElementById("privacy-cancel");
  dialog.oncancel = (e) => e.preventDefault();
  const maintenance = sessionStorage.getItem(marker) === "change";
  sessionStorage.removeItem(marker);
  const ask = async (action, fn) => {
    dialog.showModal();
    prompt.textContent = action;
    cancel.hidden = !maintenance;
    cancel.onclick = () => location.reload();
    await new Promise((resolve) => {
      prompt.onclick = async () => {
        prompt.disabled = true;
        try {
          await fn();
          resolve();
        } catch (e) {
          hint.textContent =
            e?.message === "PRF"
              ? t(
                  "This passkey cannot protect local data.",
                  "此通行密钥不支持本地数据保护。",
                )
              : t(
                  "Could not verify or update. Your data was kept. Try again.",
                  "验证或更新失败。数据已保留，请重试。",
                );
        } finally {
          prompt.disabled = false;
        }
      };
    });
    dialog.close();
  };
  await new Promise((resolve, reject) => {
    navigator.locks
      .request(
        lockName,
        maintenance ? { ifAvailable: true } : { mode: "shared" },
        async (lock) => {
          if (!lock) {
            hint.textContent = t(
              "Close other Mesh Talk windows and retry.",
              "请关闭其他 Mesh Talk 窗口后重试。",
            );
            dialog.showModal();
            prompt.onclick = () => location.reload();
            return;
          }
          const db = await openDatabase();
          let config;
          try {
            config = await read(
              db.transaction("identity").objectStore("identity").get(marker),
            );
            const action = config
              ? t("Turn off app lock", "关闭应用锁")
              : t("Turn on app lock", "启用应用锁");
            button.querySelector("span").textContent = action;
            if (maintenance) {
              hint.textContent = config
                ? t(
                    "Verify to remove local protection.",
                    "验证后移除本地保护。",
                  )
                : t(
                    "Keep this passkey. Losing it can make local chats unrecoverable. Verify twice to secure chats.",
                    "请保管好通行密钥，遗失后本地聊天可能无法恢复。需验证两次以保护聊天。",
                  );
              await ask(action, () => rotate(db, config));
              location.reload();
              return;
            }
          } finally {
            db.close();
          }
          button.onclick = () => {
            sessionStorage.setItem(marker, "change");
            location.reload();
          };
          if (config) {
            await ask(t("Unlock Mesh Talk", "解锁 Mesh Talk"), async () => {
              unlocked = { id: config.id, key: await derive(config) };
            });
            let timer, hidden;
            const timeout = document.getElementById("lock-delay");
            timeout.parentElement.hidden = false;
            timeout.value = localStorage.getItem(marker) || "60";
            timeout.onchange = () =>
              localStorage.setItem(marker, timeout.value);
            const expire = () => {
              document.documentElement.classList.add("private");
              unlocked = null;
              location.reload();
            };
            const visibility = () => {
              clearTimeout(timer);
              const delay = Number(timeout.value) * 1000;
              if (document.hidden) {
                hidden = Date.now();
                document.documentElement.classList.add("private");
                timer = setTimeout(expire, delay);
              } else if (hidden && Date.now() - hidden >= delay) expire();
              else document.documentElement.classList.remove("private");
            };
            document.addEventListener("visibilitychange", visibility);
            window.addEventListener("pagehide", () =>
              document.documentElement.classList.add("private"),
            );
            window.addEventListener("pageshow", (event) => {
              if (event.persisted) expire();
            });
            if (document.hidden) visibility();
          }
          resolve();
          await new Promise(() => {});
        },
      )
      .catch(reject);
  });
}
