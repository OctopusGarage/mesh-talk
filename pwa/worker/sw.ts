// The site build replaces the revision with a digest of the shell files.
const worker = self as unknown as ServiceWorkerGlobalScope;
const scope = worker.registration.scope;
const prefix = "mesh-talk-pwa:" + scope + ":";
const cacheName = prefix + "__SHELL_REVISION__";
const files = "__SHELL_FILES__" as unknown as Record<string, string>;
const home = new URL("./", scope).href;
const urls = new Map(
  Object.entries(files).map(([file, hash]) => [
    new URL(file, scope).href,
    hash,
  ]),
);
async function verifiedDownload(url: string) {
  const response = await fetch(url, { cache: "reload" });
  if (!response.ok || (await digest(response.clone())) !== urls.get(url))
    return null;
  return response;
}

async function digest(response: Response) {
  const hash = await crypto.subtle.digest(
    "SHA-256",
    await response.arrayBuffer(),
  );
  return Array.from(new Uint8Array(hash), (v) =>
    v.toString(16).padStart(2, "0"),
  ).join("");
}
async function installShell() {
  if (typeof files === "string") throw Error("Build the PWA before installing");
  const previous = (await caches.keys())
    .filter((name) => name.startsWith(prefix) && name !== cacheName)
    .at(-1);
  const cache = await caches.open(cacheName);
  const pending = urls.entries();
  // Build a complete separate version. A URL alone never proves that an
  // older response belongs to this release. Only inspect our own shell.
  async function copyFiles() {
    for (const [url, expected] of pending) {
      const old = previous
        ? await caches.match(url, { cacheName: previous })
        : undefined;
      const response =
        old?.ok && old.url === url && (await digest(old.clone())) === expected
          ? old
          : await verifiedDownload(url);
      if (!response) throw Error("Inconsistent PWA deployment");
      await cache.put(url, response);
    }
  }
  try {
    // Bound simultaneous bodies and finish all writers before cleanup.
    const results = await Promise.allSettled(
      Array.from({ length: 6 }, copyFiles),
    );
    for (const result of results)
      if (result.status === "rejected") throw result.reason;
  } catch (error) {
    await caches.delete(cacheName);
    throw error;
  }
}

worker.addEventListener("install", (event) => event.waitUntil(installShell()));

worker.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name.startsWith(prefix) && name !== cacheName)
          await caches.delete(name);
      }
      await worker.clients.claim();
    })(),
  );
});

worker.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;
  const url =
    request.mode === "navigate" &&
    request.url === new URL("index.html", scope).href
      ? home
      : request.url;
  if (!urls.has(url)) return;
  event.respondWith(
    caches.open(cacheName).then(async (cache) => {
      const hit = await cache.match(url);
      if (hit) return hit;
      // A cache miss during rollout must not run newer code in an older page.
      const file = await verifiedDownload(url);
      if (file) return file;
      return url === home
        ? Response.redirect(new URL("recover.html", scope).href)
        : Response.error();
    }),
  );
});

// Only ever inspect this worker's public shell. A repair fetch must match
// the active build, even if a replacement is already being served.
// Verify the bounded public shell on explicit checks and startup only. Share
// simultaneous checks, never cache a verdict across changes to Cache Storage.
let checking: Promise<boolean> | undefined;
function checkShell() {
  return (checking ??= coverage(false).finally(() => {
    checking = undefined;
  }));
}
async function coverage(repair: boolean) {
  const cache = await caches.open(cacheName);
  const present = new Set((await cache.keys()).map((request) => request.url));
  for (const [file, expected] of Object.entries(files)) {
    const url = new URL(file, scope).href;
    if (present.has(url)) {
      const cached = await cache.match(url);
      if (cached?.ok && (await digest(cached)) === expected) continue;
    }
    if (!repair) return false;
    const response = await verifiedDownload(url);
    if (!response) return false;
    await cache.put(url, response);
  }
  return true;
}
worker.addEventListener("message", (event) => {
  const port = event.ports[0];
  const source = event.source;
  if (!source || !("url" in source) || !source.url.startsWith(scope)) {
    port?.postMessage(false);
    return;
  }
  if (port && event.data === "build") {
    port.postMessage(cacheName.slice(prefix.length, prefix.length + 10));
    return;
  }
  if (port && event.data === "activate-alone") {
    event.waitUntil(
      (async () => {
        const windows = await worker.clients.matchAll({
          type: "window",
          includeUncontrolled: true,
        });
        if (
          windows.some(
            (client) => client.url.startsWith(scope) && client.id !== source.id,
          )
        ) {
          port.postMessage(false);
          return;
        }
        await worker.skipWaiting();
        port.postMessage(true);
      })(),
    );
    return;
  }
  if (
    !port ||
    !["check-shell", "repair-shell", "verify-and-repair"].includes(event.data)
  )
    return;
  event.waitUntil(
    (event.data === "check-shell" ? checkShell() : coverage(true)).then(
      (ok) => port.postMessage(ok),
      () => port.postMessage(false),
    ),
  );
});
// Only installed clients that need wake recovery create this separate cache.
// The two newest distinct targets are enough to distinguish one from many.
// Never store the payload, a mailbox, a peer id or the notification text.
async function rememberNotice(hint: { token: string; issuedAt: number }) {
  const name = scope + ".notice-wake";
  if (!(await caches.has(name))) return;
  await worker.navigator.locks.request(name, async () => {
    const cache = await caches.open(name);
    const last = await (await cache.match(name))?.json();
    const seen = last?.seen ?? 0;
    if (hint.issuedAt <= seen) return;
    const prior: typeof hint[] = last?.hints ?? [];
    const hints = [hint, ...prior.filter(h =>
      h.token !== hint.token && h.issuedAt > hint.issuedAt - 180000,
    )].sort((a, b) => b.issuedAt - a.issuedAt).slice(0, 2);
    await cache.put(name, Response.json({ seen, hints }));
  });
}
// Read only the disposable presentation record. Never create, migrate or
// unlock the app database, open a conversation or fetch content on push.
const previewSlot = "notice-presentation-v1";
// A missing local result can otherwise look exactly like a successful
// generic lookup. Only fixed codes may accompany the OS notification.
type PreviewFailure = "record" | "cache" | "subscription" | "expired" | "unavailable" | "timeout";
class PreviewMiss extends Error {
  constructor(readonly code: PreviewFailure) { super(); }
}
function previewRecord(signal: AbortSignal) {
  type Preview = {
    key: CryptoKey;
    payload: { encrypted: ArrayBuffer; iv: Uint8Array<ArrayBuffer> };
  };
  return new Promise<{ record: Preview } | { background: Uint8Array } | undefined>((resolve, reject) => {
    const open = indexedDB.open("mesh-talk-pwa-devices");
    open.onupgradeneeded = () => open.transaction?.abort();
    open.onerror = () => reject(open.error);
    open.onsuccess = () => {
      const db = open.result;
      try {
        if (signal.aborted) return resolve(undefined);
        const tx = db.transaction("identity");
        const store = tx.objectStore("identity");
        const read = store.get(previewSlot);
        tx.onabort = () => reject(tx.error);
        // A key that cannot be deserialized is distinct from deletion.
        // Never reopen a new transaction to prove consent on this path.
        const readBackground = () => {
          try {
            if (signal.aborted) return resolve(undefined);
            const key = store.getKey(previewSlot);
            const bytes = store.get(previewSlot + "/salt");
            tx.oncomplete = () => {
              try {
                const value = bytes.result;
                resolve(key.result === previewSlot && value instanceof Uint8Array
                  ? { background: value } : undefined);
              } catch (error) {
                reject(error);
              }
            };
          } catch (error) {
            reject(error);
          }
        };
        read.onerror = event => {
          if (read.error?.name !== "DataCloneError") return;
          event.preventDefault();
          readBackground();
        };
        read.onsuccess = () => {
          try {
            const record = read.result;
            if (record != null) return resolve({ record });
          } catch (error) {
            if (!(error instanceof DOMException && error.name === "DataCloneError"))
              return reject(error);
          }
          readBackground();
        };
      } catch (error) {
        reject(error);
      } finally {
        db.close();
      }
    };
  });
}
async function backgroundLabels(signal: AbortSignal, committed?: Uint8Array) {
  const name = scope + ".notice-labels";
  // Current installations store the whole subscription-bound view in
  // IndexedDB. Only a legacy salt or an absent API needs Cache Storage.
  let bytes: Uint8Array<ArrayBuffer>;
  if (!committed || committed.length === 32) {
    const response = await caches.match(name, { cacheName: name });
    if (!response || signal.aborted) throw new PreviewMiss("cache");
    bytes = new Uint8Array(await response.arrayBuffer());
    if (committed && !committed.every((byte, i) => byte === bytes[i]))
      throw new PreviewMiss("unavailable");
  } else if (committed.buffer instanceof ArrayBuffer) {
    bytes = new Uint8Array(committed.buffer, committed.byteOffset, committed.byteLength);
  } else throw new PreviewMiss("unavailable");
  if (bytes.length < 60 || bytes.length > 44 + 32768)
    throw new PreviewMiss("unavailable");
  // A cold wake may see an empty first lookup. Only an existing encrypted
  // view qualifies for a second read. Never create or replace a subscription.
  const manager = worker.registration.pushManager;
  signal.throwIfAborted();
  let sub = await manager.getSubscription();
  if (!sub && !signal.aborted) sub = await manager.getSubscription();
  const auth = sub?.getKey("auth");
  if (!auth || auth.byteLength !== 16 || signal.aborted)
    throw new PreviewMiss("subscription");
  const utf8 = new TextEncoder();
  const source = await crypto.subtle.importKey("raw", auth, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt: bytes.subarray(0, 32),
      info: utf8.encode("mesh-talk/local-labels/v1/" + name) },
    source, { name: "AES-GCM", length: 256 }, false, ["decrypt"],
  );
  const clear = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: bytes.subarray(32, 44), additionalData: utf8.encode(name) },
    key, bytes.subarray(44),
  ).catch(() => undefined);
  if (!clear || signal.aborted) throw new PreviewMiss("unavailable");
  const view = JSON.parse(new TextDecoder().decode(clear));
  const age = Date.now() - view.at;
  if (Number.isSafeInteger(view.at) && age >= 0 && age < 7 * 86400000) return view;
  throw new PreviewMiss("expired");
}
async function readLabels(signal: AbortSignal) {
  // An absent API on a background wake differs from a missing, damaged
  // or cleared record. Never override an explicit local privacy decision.
  if (!globalThis.indexedDB) return backgroundLabels(signal);
  // A suspended WebKit storage connection can abort the first transaction.
  // Reopen once for transient failures only. Absence is a privacy decision.
  const row = await previewRecord(signal).catch(error => {
    if (signal.aborted || !["AbortError", "InvalidStateError", "UnknownError"].includes(error?.name))
      throw error;
    return previewRecord(signal);
  });
  if (!row) throw new PreviewMiss("record");
  signal.throwIfAborted();
  if ("background" in row) return backgroundLabels(signal, row.background);
  const { record } = row;
  if (record.payload.encrypted.byteLength > 32768)
    throw new PreviewMiss("unavailable");
  const { key, payload } = record;
  const clear = await crypto.subtle.decrypt(
    { name: "AES-GCM", iv: payload.iv, additionalData: new TextEncoder().encode(previewSlot) },
    key, payload.encrypted,
  );
  return JSON.parse(new TextDecoder().decode(clear));
}
async function previewText(token: string, signal: AbortSignal) {
  const view = await readLabels(signal);
  if (!view || signal.aborted) return;
  const { test, labels, zh } = view;
  if (token === test) return {
    title: "Mesh Talk",
    body: zh ? "通知测试成功" : "Test notification received",
  };
  const name = labels[token];
  if (typeof name === "string" && name && name.length <= 96)
    return { title: name, body: zh ? "有一条新消息" : "New message" };
  return { title: "Mesh Talk", body: zh ? "聊天有新动态" : "New chat activity" };
}
async function displayNotice(data: { token: string; issuedAt: number }) {
  // One budget for lock contention, cold storage and decryption. Release the
  // shared lock even if WebKit never finishes opening the database.
  const controller = new AbortController();
  const { signal } = controller;
  let timer: number | undefined;
  const deadline = new Promise<undefined>(resolve => {
    timer = setTimeout(() => {
      controller.abort();
      resolve(undefined);
    }, 1200);
  });
  let preview;
  let fallback: PreviewFailure | undefined;
  try {
    const read = () => Promise.race([previewText(data.token, signal), deadline]);
    // A worker with no lock manager can still read a single atomic snapshot.
    // Never bypass a busy lock or retry after an aborted request.
    preview = await (worker.navigator.locks?.request
      ? worker.navigator.locks.request(previewSlot, { mode: "shared", signal }, read)
      : read());
  } catch (error) {
    fallback = error instanceof PreviewMiss ? error.code : "unavailable";
  } finally {
    clearTimeout(timer);
  }
  if (signal.aborted) fallback = "timeout";
  // Keep failure evidence on this notification only. Never include errors,
  // a peer identifier, a permission setting, or the resolved label in data.
  await worker.registration.showNotification(preview?.title ?? "Mesh Talk", {
    body: preview?.body ?? (/^zh/i.test(navigator.language)
      ? "聊天有新动态" : "New chat activity"),
    icon: new URL("icon-192.png", scope).href,
    tag: data.token,
    data: fallback ? { ...data, fallback } : data,
  });
  await rememberNotice(data).catch(() => {});
}
// A hint expedites a normal authenticated read only in a visible client.
// Background delivery never opens a chat or obtains a message key here.
async function wakeInbox(token: string) {
  for (const client of await worker.clients.matchAll({ type: "window" })) {
    if (client.frameType !== "top-level" || client.visibilityState !== "visible") continue;
    const url = new URL(client.url);
    url.hash = "";
    if (url.href === home || url.href === home + "index.html")
      client.postMessage({ type: "inbox-notice", token });
  }
}
worker.addEventListener("push", (event) => {
  let token: unknown;
  try {
    token = event.data?.json().token;
  } catch {
    return;
  }
  if (typeof token !== "string" || !/^[a-f0-9]{32}$/.test(token)) return;
  const data = { token, issuedAt: Date.now() };
  event.waitUntil(
    Promise.all([
      worker.navigator.setAppBadge?.().catch(() => {}),
      wakeInbox(token).catch(() => {}),
      displayNotice(data),
    ]),
  );
});
async function openNotification(token: string) {
  const windows = await worker.clients.matchAll({ type: "window" }).catch(() => []);
  // Only the controlled app entry can receive an intent. Exclude repair,
  // invitation and embedded pages even when they share this worker's scope.
  const target = windows.find((client) => {
    const url = new URL(client.url);
    url.hash = "";
    return client.frameType === "top-level" &&
      (url.href === home || url.href === home + "index.html");
  });
  if (target) {
    try {
      const focused = await target.focus();
      focused.postMessage({ type: "open-notification", token });
      return;
    } catch {
      // A suspended window may reject focus. openWindow can either cold
      // start or return that same document without navigating it.
    }
  }
  const opened = await worker.clients.openWindow(home + "#alert=" + token);
  if (opened && target && opened.id === target.id)
    opened.postMessage({ type: "open-notification", token });
}
worker.addEventListener("notificationclick", (event) => {
  const token: unknown = event.notification.data?.token ?? event.notification.tag;
  event.notification.close();
  if (typeof token === "string" && /^[a-f0-9]{32}$/.test(token))
    event.waitUntil(openNotification(token));
});
