// The site build replaces the revision with a digest of the shell files.
const scope = self.registration.scope;
const prefix = "mesh-talk-pwa:" + scope + ":";
const cacheName = prefix + "__SHELL_REVISION__";
const files = "__SHELL_FILES__";
const home = new URL("./", scope).href;
const urls = new Set(
  Object.keys(files).map((file) => new URL(file, scope).href),
);

async function installShell() {
  if (typeof files === "string") throw Error("Build the PWA before installing");
  const cache = await caches.open(cacheName);
  try {
    await cache.addAll(
      Array.from(urls, (url) => new Request(url, { cache: "reload" })),
    );
    // An edge may still serve the previous release with HTTP 200. Never
    // activate a mixed shell or remove the last working cache in that case.
    for (const [path, expected] of Object.entries(files)) {
      const response = await cache.match(new URL(path, scope).href);
      const hash = await crypto.subtle.digest(
        "SHA-256",
        await response.arrayBuffer(),
      );
      const actual = Array.from(new Uint8Array(hash), (v) =>
        v.toString(16).padStart(2, "0"),
      ).join("");
      if (actual !== expected) throw Error("Inconsistent PWA deployment");
    }
  } catch (error) {
    await caches.delete(cacheName);
    throw error;
  }
}

self.addEventListener("install", (event) => event.waitUntil(installShell()));

self.addEventListener("activate", (event) => {
  event.waitUntil(
    (async () => {
      for (const name of await caches.keys()) {
        if (name.startsWith(prefix) && name !== cacheName)
          await caches.delete(name);
      }
      await self.clients.claim();
    })(),
  );
});

self.addEventListener("fetch", (event) => {
  const { request } = event;
  if (request.method !== "GET") return;
  const url =
    request.mode === "navigate" &&
    request.url === new URL("index.html", scope).href
      ? home
      : request.url;
  if (!urls.has(url)) return;
  event.respondWith(
    caches
      .open(cacheName)
      .then(async (cache) => (await cache.match(url)) || fetch(request)),
  );
});
