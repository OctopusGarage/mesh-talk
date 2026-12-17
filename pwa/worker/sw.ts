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
  const cache = await caches.open(cacheName);
  try {
    await cache.addAll(
      Array.from(urls.keys(), (url) => new Request(url, { cache: "reload" })),
    );
    // An edge may still serve the previous release with HTTP 200. Never
    // activate a mixed shell or remove the last working cache in that case.
    for (const [path, expected] of Object.entries(files)) {
      const response = await cache.match(new URL(path, scope).href);
      if (!response) throw Error("Missing PWA asset");
      const actual = await digest(response);
      if (actual !== expected) throw Error("Inconsistent PWA deployment");
    }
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
worker.addEventListener("push", (event) => {
  let token: unknown;
  try {
    token = event.data?.json().token;
  } catch {
    return;
  }
  if (typeof token !== "string" || !/^[a-f0-9]{32}$/.test(token)) return;
  event.waitUntil(
    Promise.all([
      worker.navigator.setAppBadge?.().catch(() => {}),
      worker.registration.showNotification("Mesh Talk", {
        body: /^zh/i.test(navigator.language)
          ? "邮箱有新动态"
          : "New mailbox activity",
        icon: new URL("icon-192.png", scope).href,
        tag: token,
        data: { token },
      }),
    ]),
  );
});
worker.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const token: unknown = event.notification.data?.token;
  if (typeof token === "string" && /^[a-f0-9]{32}$/.test(token))
    event.waitUntil(worker.clients.openWindow(home + "#alert=" + token));
});
