import { openDatabase, retireDevice, onRetire } from "./device.js";
import { hex, unhex, utf8 } from "./wire.js";
import type { Bytes } from "./wire.js";

interface LockConfig {
  id: string;
  salt: Bytes;
  iv: Bytes;
  credential: ArrayBuffer;
  check: ArrayBuffer;
}
type Challenge = Omit<LockConfig, "check"> & { check?: ArrayBuffer };
type Protector = CryptoKey | { locked: string };
interface Envelope {
  version: 1;
  protector: Protector;
  iv: Bytes;
  sealed: ArrayBuffer;
}
export type StorageKey = Protector | Envelope;
const context = utf8("mesh-talk/local-storage/v1");
const makeProtector = () =>
  crypto.subtle.generateKey({ name: "AES-GCM", length: 256 }, false, [
    "encrypt",
    "decrypt",
  ]);
async function sealSecret(
  raw: Bytes,
  key: CryptoKey,
  protector: Protector,
): Promise<Envelope> {
  const iv = random().slice(0, 12);
  return {
    version: 1,
    protector,
    iv,
    sealed: await crypto.subtle.encrypt(
      { name: "AES-GCM", iv, additionalData: context },
      key,
      raw,
    ),
  };
}
async function openSecret(record: Envelope, key: CryptoKey) {
  if (record.version !== 1) throw Error("Unknown storage format");
  return new Uint8Array(
    await crypto.subtle.decrypt(
      { name: "AES-GCM", iv: record.iv, additionalData: context },
      key,
      record.sealed,
    ),
  );
}
export async function createStorageKey() {
  const key = await makeProtector(),
    raw = random();
  try {
    return await sealSecret(raw, key, key);
  } finally {
    raw.fill(0);
  }
}
function importSecret(raw: Bytes) {
  return crypto.subtle.importKey("raw", raw, "AES-GCM", false, [
    "encrypt",
    "decrypt",
  ]);
}
interface ProtectedField {
  iv: Bytes;
  encrypted: ArrayBuffer;
}

const lockName = "mesh-talk/privacy";
const marker = "app-lock-v1";
const random = () => crypto.getRandomValues(new Uint8Array(32));
const read = <T>(req: IDBRequest<T>) =>
  new Promise<T>((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
let unlocked: { id: string; key: CryptoKey } | null = null;
onRetire(() => {
  unlocked = null;
});
export async function unlockKey(record: StorageKey): Promise<CryptoKey> {
  if (!("protector" in record)) return resolveProtector(record);
  const raw = await openSecret(record, resolveProtector(record.protector));
  try {
    return await importSecret(raw);
  } finally {
    raw.fill(0);
  }
}
export function isUnlocked(id: string) {
  return !!unlocked && unlocked.id === id;
}
function resolveProtector(record: Protector) {
  if (!("locked" in record)) return record;
  if (unlocked?.id !== record.locked) throw Error("Locked");
  return unlocked.key;
}
async function derive(config: Challenge) {
  const assertion = await navigator.credentials.get({
    publicKey: {
      challenge: random(),
      allowCredentials: [{ type: "public-key", id: config.credential }],
      userVerification: "required",
      timeout: 60000,
      extensions: { prf: { eval: { first: config.salt } } },
    },
  });
  if (!(assertion instanceof PublicKeyCredential)) throw Error("PRF");
  const material = assertion.getClientExtensionResults().prf?.results?.first;
  if (!material) throw Error("PRF");
  const secret = ArrayBuffer.isView(material)
    ? new Uint8Array(material.buffer, material.byteOffset, material.byteLength)
    : new Uint8Array(material);
  let key: CryptoKey;
  try {
    key = await crypto.subtle.importKey("raw", secret, "AES-GCM", false, [
      "encrypt",
      "decrypt",
    ]);
  } finally {
    secret.fill(0);
  }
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
async function rotate(db: IDBDatabase, config: LockConfig | null | undefined) {
  const store = "identity",
    name = "message-storage-key";
  const prior: StorageKey | undefined = await read(
    db.transaction(store).objectStore(store).get(name),
  );
  const previous = prior && "protector" in prior ? prior.protector : prior;
  if (
    config
      ? !previous || !("locked" in previous) || previous.locked !== config.id
      : previous && "locked" in previous
  )
    throw Error("Inconsistent app lock");
  let old: CryptoKey | undefined, next: CryptoKey, protector: Protector;
  if (config) {
    old = await derive(config);
    next = await crypto.subtle.generateKey(
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt", "decrypt"],
    );
    config = null;
    protector = next;
  } else {
    old = previous as CryptoKey | undefined;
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
    if (
      !(credential instanceof PublicKeyCredential) ||
      !credential.getClientExtensionResults().prf?.enabled
    )
      throw Error("PRF");
    const challenge = {
      id: hex(random()),
      salt: random(),
      credential: credential.rawId,
      iv: random().slice(0, 12),
    };
    next = await derive(challenge);
    const check = await crypto.subtle.encrypt(
      { name: "AES-GCM", iv: challenge.iv },
      next,
      unhex(challenge.id, 32),
    );
    config = { ...challenge, check };
    await derive(config);
    protector = { locked: config.id };
  }
  // Legacy, non-exportable data keys require one atomic conversion. Future
  // lock changes only replace the envelope and lock marker, even for OPFS.
  const modern = prior && "protector" in prior;
  const raw = modern ? await openSecret(prior, old!) : random();
  let record: Envelope;
  try {
    record = await sealSecret(raw, next, protector);
    if (!modern) next = await importSecret(raw);
  } finally {
    raw.fill(0);
  }
  const names = modern ? ["identity"] : [...db.objectStoreNames];
  const changes: { table: string; id: IDBValidKey; value: unknown }[] = [];
  let total = 0;
  for (const table of modern ? [] : names) {
    const keys = await read(
      db.transaction(table).objectStore(table).getAllKeys(undefined, 8193),
    );
    if (keys.length > 8192) throw Error("Capacity");
    for (const id of keys) {
      const value = await read(
        db.transaction(table).objectStore(table).get(id),
      );
      const field: ProtectedField | undefined =
        table === "outbox" ? value.draft : value;
      if (!field?.encrypted) continue;
      total += field.encrypted.byteLength;
      if (total > 32 * 1024 * 1024) throw Error("Capacity");
      if (!old) throw Error("Missing storage key");
      const additionalData = utf8(String(id));
      const bytes = await crypto.subtle.decrypt(
        { name: "AES-GCM", iv: field.iv, additionalData },
        old,
        field.encrypted,
      );
      try {
        field.iv = random().slice(0, 12);
        field.encrypted = await crypto.subtle.encrypt(
          { name: "AES-GCM", iv: field.iv, additionalData },
          next,
          bytes,
        );
      } finally {
        new Uint8Array(bytes).fill(0);
      }
      changes.push({ table, id, value });
    }
  }
  await new Promise<void>((resolve, reject) => {
    const tx = db.transaction(names, "readwrite");
    tx.oncomplete = () => resolve();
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
// Sliding is a second way to activate the same button. Start WebAuthn on
// release, while the user activation is live. Never authenticate on move.
function slideToUnlock(dialog: HTMLDialogElement, button: HTMLButtonElement) {
  let drag: { id: number; x: number; y: number; range: number } | undefined;
  let suppressClick = false;
  const reset = () => {
    drag = undefined;
    dialog.removeAttribute("data-dragging");
    dialog.style.removeProperty("--travel");
    dialog.style.removeProperty("--progress");
  };
  const cancel = () => {
    if (drag) suppressClick = true;
    reset();
  };
  button.onpointerdown = (event) => {
    if (!event.isPrimary || drag) return cancel();
    if (event.button !== 0 || button.disabled) return;
    suppressClick = false;
    const range = Math.max(1, button.clientWidth - button.clientHeight);
    drag = { id: event.pointerId, x: event.clientX, y: event.clientY, range };
    button.setPointerCapture(event.pointerId);
  };
  function move(event: PointerEvent) {
    if (!drag || event.pointerId !== drag.id) return 0;
    const dx = event.clientX - drag.x;
    const dy = Math.abs(event.clientY - drag.y);
    if (dy > 36) {
      cancel();
      return 0;
    }
    if (Math.abs(dx) + dy < 7 && !suppressClick) return 0;
    suppressClick = true;
    const progress = Math.max(0, Math.min(1, dx / drag.range));
    dialog.setAttribute("data-dragging", "");
    dialog.style.setProperty("--travel", progress * drag.range + "px");
    dialog.style.setProperty("--progress", String(progress));
    return progress;
  }
  button.onpointermove = move;
  button.onpointerup = (event) => {
    if (!drag || event.pointerId !== drag.id) return;
    const complete = move(event) >= 0.72;
    reset();
    if (complete && !document.hidden) button.click();
  };
  button.onpointercancel = button.onlostpointercapture = cancel;
  button.addEventListener(
    "click",
    (event) => {
      if (event.detail && suppressClick) event.stopImmediatePropagation();
    },
    true,
  );
  document.addEventListener("visibilitychange", cancel);
  dialog.addEventListener(
    "close",
    () => {
      document.removeEventListener("visibilitychange", cancel);
    },
    { once: true },
  );
}
export async function privacy(t: Translate, beforeLockReload: () => void) {
  const button = document.getElementById("app-lock");
  const dialog = document.getElementById("privacy-gate");
  const prompt = document.getElementById("privacy-action");
  const label = document.getElementById("privacy-label");
  const hint = document.getElementById("privacy-status");
  const cancel = document.getElementById("privacy-cancel");
  if (
    !(dialog instanceof HTMLDialogElement) ||
    !(prompt instanceof HTMLButtonElement) ||
    !label ||
    !hint ||
    !button ||
    !cancel
  )
    throw Error("Missing privacy controls");
  dialog.oncancel = (e) => e.preventDefault();
  const maintenance = sessionStorage.getItem(marker) === "change";
  sessionStorage.removeItem(marker);
  const ask = async (action: string, fn: () => Promise<void>) => {
    label.textContent = action;
    if (!maintenance) {
      dialog.dataset.unlock = "";
      slideToUnlock(dialog, prompt);
    }
    cancel.hidden = !maintenance;
    cancel.onclick = () => location.reload();
    dialog.showModal();
    await new Promise<void>((resolve) => {
      prompt.onclick = async () => {
        if (prompt.disabled || !dialog.open || document.hidden) return;
        prompt.disabled = true;
        dialog.dataset.verifying = "";
        if (!maintenance) hint.textContent = "";
        label.textContent = t("Verifying…", "正在验证…");
        try {
          await fn();
          resolve();
        } catch (e) {
          hint.textContent =
            e instanceof Error && e.message === "PRF"
              ? t(
                  "This passkey cannot protect local data.",
                  "此通行密钥不支持本地数据保护。",
                )
              : !maintenance &&
                  e instanceof DOMException &&
                  e.name === "NotAllowedError"
                ? t(
                    "Still locked. Your data was kept. Try again.",
                    "未完成验证，聊天仍已锁定。",
                  )
                : t(
                    "Could not verify or update. Your data was kept. Try again.",
                    "验证或更新失败。数据已保留，请重试。",
                  );
          label.textContent = action;
          delete dialog.dataset.verifying;
          prompt.disabled = false;
        }
      };
    });
    dialog.close();
  };
  await new Promise<void>((resolve, reject) => {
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
          let config: LockConfig | undefined;
          try {
            config = await read(
              db.transaction("identity").objectStore("identity").get(marker),
            );
            const action = config
              ? t("Turn off app lock", "关闭应用锁")
              : t("Turn on app lock", "启用应用锁");
            const label = button.querySelector("span");
            if (!label) throw Error("Missing privacy label");
            label.textContent = action;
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
            await ask(t("Slide right to verify", "右滑开始验证"), async () => {
              unlocked = { id: config.id, key: await derive(config) };
            });
            let timer: number | undefined, hidden: number | undefined;
            const timeout = document.getElementById("lock-delay");
            if (
              !(timeout instanceof HTMLSelectElement) ||
              !timeout.parentElement
            )
              throw Error("Missing lock delay");
            timeout.parentElement.hidden = false;
            timeout.value = localStorage.getItem(marker) || "60";
            timeout.onchange = () =>
              localStorage.setItem(marker, timeout.value);
            const expire = () => {
              document.documentElement.classList.add("private");
              retireDevice();
              try {
                beforeLockReload();
              } finally {
                location.reload();
              }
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
          await new Promise<void>(() => {});
        },
      )
      .catch(reject);
  });
}
