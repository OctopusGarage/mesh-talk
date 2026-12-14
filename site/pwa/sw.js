// The Pages build replaces the revision with a digest of the shell files.
const scope = self.registration.scope;
const prefix = "mesh-talk-pwa:" + scope + ":";
const cacheName = prefix + "__SHELL_REVISION__";
const files = [
  "./",
  "app.js",
  "chat.css",
  "device.js",
  "enroll.js",
  "recipient.js",
  "message.js",
  "mailbox.js",
  "office.js",
  "receipt.js",
  "ratchet.js",
  "outbox.js",
  "wire.js",
  "envelope.js",
  "manifest.webmanifest",
  "icon-192.png",
  "icon-512.png",
];
const urls = files.map((file) => new URL(file, scope).href);

self.addEventListener("install", (event) => {
  event.waitUntil(
    caches
      .open(cacheName)
      .then((cache) =>
        cache.addAll(urls.map((url) => new Request(url, { cache: "reload" }))),
      ),
  );
});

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
      ? urls[0]
      : request.url;
  if (!urls.includes(url)) return;
  event.respondWith(
    caches
      .open(cacheName)
      .then(async (cache) => (await cache.match(url)) || fetch(request)),
  );
});
