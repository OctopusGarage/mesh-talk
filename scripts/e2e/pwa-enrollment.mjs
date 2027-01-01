// Run from the repository root with a built mesh-talk-node and frontend Playwright.
import { phoneCode, verifyWebKitNotices, webKitNoticeProbe } from "../validation/pwa-shell.mjs";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, generateKeyPairSync, X509Certificate } from "node:crypto";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { copyFile, mkdtemp, readFile, rm } from "node:fs/promises";
import { request } from "node:http";
import { createServer } from "node:https";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import {
  chromium,
  webkit,
} from "../../frontend/node_modules/playwright/index.mjs";
import { startReport, checkRuntime, finishReport, recordFailure } from "../evals/pwa-runtime.mjs";
import { waitForCommit } from "../validation/pwa-phone-pair.mjs";
import { capturePhone, openChatConnections, verifyPhoneAudit } from "../validation/pwa-capture.mjs";
import { buildPublicSite } from "../../tools/help/build-site.mjs";

async function readPhoneCode(page, link) {
  const { markup: svg, size, decoder } = phoneCode(link);
  await page.addScriptTag({ path: decoder });
  const result = await page.evaluate(
    async ({ markup, size }) => {
      const image = new Image();
      image.src =
        "data:image/svg+xml;charset=utf-8," + encodeURIComponent(markup);
      await image.decode();
      const canvas = document.createElement("canvas");
      canvas.height = canvas.width = size;
      const context = canvas.getContext("2d");
      context.drawImage(image, 0, 0);
      return window.jsQR(
        context.getImageData(0, 0, size, size).data,
        size,
        size,
      )?.data;
    },
    { markup: svg, size },
  );
  assert.ok(result === link, "Phone invitation QR could not be read");
  return result;
}

const dir = await mkdtemp(join(tmpdir(), "mesh-talk-browser-enrollment-"));
const servers = [];
let browser;
let child;
let exited;
let peer;
let peerExit;

async function readMatch(lines, pattern) {
  let timer;
  const timeout = new Promise((_, reject) => {
    timer = setTimeout(
      () =>
        reject(
          Error("Timed out waiting for node output matching " + pattern.source),
        ),
      120000,
    );
  });
  try {
    for (;;) {
      const { value, done } = await Promise.race([lines.next(), timeout]);
      assert.ok(!done, "Node exited before expected output");
      const match = pattern.exec(value);
      if (match) return match[1];
    }
  } finally {
    clearTimeout(timer);
  }
}

function forwardUpgrade(server, port, connected) {
  server.on("upgrade", (req, socket, head) => {
    const upstreamPort = port();
    if (!upstreamPort) return socket.destroy();
    const upstream = request({
      hostname: "127.0.0.1",
      port: upstreamPort,
      path: req.url,
      headers: req.headers,
    });
    upstream.on("upgrade", (reply, remote, buffer) => {
      connected(socket);
      socket.on("error", () => remote.destroy());
      remote.on("error", () => socket.destroy());
      socket.on("close", () => remote.destroy());
      remote.on("close", () => socket.destroy());
      socket.write(
        "HTTP/1.1 101 Switching Protocols\r\n" +
          Object.entries(reply.headers)
            .map(([k, v]) => k + ": " + v)
            .join("\r\n") +
          "\r\n\r\n",
      );
      if (buffer.length) socket.write(buffer);
      if (head.length) remote.write(head);
      remote.pipe(socket).pipe(remote);
    });
    upstream.on("response", (r) => {
      r.resume();
      socket.destroy();
    });
    upstream.on("error", () => socket.destroy());
    upstream.end();
  });
}
async function listen(server) {
  servers.push(server);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return "https://localhost:" + server.address().port;
}

let complete = false;
try {
  startReport();
  await buildPublicSite({
    out: join(dir, "site"),
    developmentPwa: process.env.PWA_TEST_DEV === "1",
  });
  const key = join(dir, "key.pem");
  const cert = join(dir, "cert.pem");
  execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=localhost",
      "-addext",
      "subjectAltName=DNS:localhost",
      "-keyout",
      key,
      "-out",
      cert,
    ],
    { stdio: "ignore" },
  );
  const tls = { key: await readFile(key), cert: await readFile(cert) };
  const spki = new X509Certificate(tls.cert).publicKey.export({
    type: "spki",
    format: "der",
  });
  const useWebKit = process.env.PWA_TEST_BROWSER_CHANNEL === "webkit";
  // WebKit has no Chromium SPKI flag. Allow this fixture's ephemeral TLS
  // endpoints only inside the disposable test contexts.
  const contextOptions = { locale: "en-US", ignoreHTTPSErrors: useWebKit };
  browser = useWebKit
    ? await webkit.launch()
    : await chromium.launch({
        channel: process.env.PWA_TEST_BROWSER_CHANNEL || undefined,
        args: [
          "--ignore-certificate-errors-spki-list=" +
            createHash("sha256").update(spki).digest("base64"),
        ],
      });

  let staleStyle = true,
    nextBuild = false;
  // Exercise the installer's hash check with a usable but different sheet.
  // Empty sheets stop at the launch cover before the installer can run.
  const currentStyle = await readFile(join(dir, "site/pwa/chat.css"), "utf8");
  const previousStyle = currentStyle + "\n:root { --previous-revision: 1; }";
  const changedStyle = currentStyle + "\n/* new revision */";
  const changedHome = await readFile(join(dir, "site/pwa/index.html"), "utf8") +
    "\n<!-- new revision -->";
  const updateReads = [];
  let workerRequests = 0;
  async function serveInstallation(req, res) {
    const match = /^\/mesh-talk\/pwa\/([a-z0-9_.-]*)$/i.exec(req.url.split("?")[0]);
    if (!match || match[1].startsWith(".")) return res.writeHead(404).end();
    if (match[1] === "index.html") {
      return res.writeHead(307, { Location: "/mesh-talk/pwa/" }).end();
    }
    const name = match[1] || "index.html";
    if (useWebKit && name === "notice-probe.html")
      return res.writeHead(200, { "Content-Type": "text/html" }).end("<!doctype html>");
    if (useWebKit && name === "notice-probe.js")
      return res.writeHead(200, { "Content-Type": "application/javascript" }).end(webKitNoticeProbe);
    if (name === "sw.js") workerRequests++;
    if (nextBuild && name !== "sw.js") updateReads.push(name);
    const types = {
      js: "application/javascript",
      wasm: "application/wasm",
      txt: "text/plain",
      css: "text/css",
      html: "text/html",
      png: "image/png",
      webmanifest: "application/manifest+json",
      svg: "image/svg+xml",
    };
    try {
      const body =
        nextBuild && name === "index.html" ? changedHome :
        name === "chat.css" && (nextBuild || staleStyle)
          ? (nextBuild ? changedStyle : previousStyle)
          : await readFile(join(dir, "site", "pwa", name));
      res
        .writeHead(200, { "Content-Type": types[name.split(".").pop()] })
        .end(
          nextBuild && name === "sw.js"
            ? body
                .toString()
                .replace(/"chat.css":"[a-f0-9]{64}"/, '"chat.css":"' +
                  createHash("sha256").update(changedStyle).digest("hex") + '"')
                .replace(/"\.\/":"[a-f0-9]{64}"/, '"./":"' +
                  createHash("sha256").update(changedHome).digest("hex") + '"')
                .replace(
                  'const cacheName = prefix + "',
                  'const cacheName = prefix + "next-',
                )
            : body,
        );
    } catch {
      res.writeHead(404).end();
    }
  }
  const origin = await listen(createServer(tls, serveInstallation));
  const previewOrigin = await listen(createServer(tls, serveInstallation));
  const rollout = await browser.newContext(contextOptions);
  try {
    const page = await rollout.newPage();
    await page.goto(origin + "/mesh-talk/pwa/");
    await page.waitForFunction(() =>
      document.querySelector("#offline-status").textContent.includes("failed"),
    );
    assert.deepEqual(await page.evaluate(() => caches.keys()), []);
    const firstDocument = await page.locator("main").elementHandle();
    const failedRequests = workerRequests;
    staleStyle = false;
    // The first registration was discarded. A reconnect should recover
    // without replacing the document or starting a second install.
    await page.evaluate(() => {
      window.dispatchEvent(new Event("online"));
      window.dispatchEvent(new Event("online"));
    });
    await page.waitForFunction(() =>
      document.querySelector("#offline-status").textContent.includes("Ready"),
    );
    assert.ok(await firstDocument.evaluate((main) => main.isConnected));
    assert.equal(workerRequests, failedRequests + 1);
    assert.ok(await page.locator("#repair").evaluate((button) => button.hidden));
    assert.match(await page.locator("#app-build").textContent(), /[0-9a-f]{10}/);
    assert.equal((await page.evaluate(() => caches.keys())).length, 1);
    await page.locator("#scan").waitFor();
    const launch = () =>
      page.evaluate(async () => {
        const nav = performance.getEntriesByType("navigation")[0];
        const cache = await caches.open((await caches.keys())[0]);
        let bytes = 0;
        for (const request of await cache.keys())
          bytes += (await (await cache.match(request)).arrayBuffer())
            .byteLength;
        return {
          shellBytes: bytes,
          usableMs: Math.round(
            performance.getEntriesByName("chat-ready")[0]?.startTime ??
              performance.now(),
          ),
          loadMs: Math.round(nav.loadEventEnd),
          transferBytes:
            nav.transferSize +
            performance
              .getEntriesByType("resource")
              .reduce((n, r) => n + r.transferSize, 0),
        };
      });
    const cold = await launch();
    assert.ok(
      await page.evaluate(async () => {
        const cache = await caches.open((await caches.keys())[0]);
        return (
          (await cache.match("./mesh_talk_protocol.js"))?.ok &&
          (await cache.match("./mesh_talk_protocol_bg.wasm"))?.ok
        );
      }),
      "The published protocol binding must be available offline",
    );
    // Re-registering a working installation can stall during a Wi-Fi
    // handoff. Its version and offline checks must still be available.
    await page.addInitScript(() => {
      if (navigator.serviceWorker.controller)
        navigator.serviceWorker.register = () => new Promise(() => {});
    });
    await page.reload();
    await page.locator("#scan").waitFor();
    const warm = await launch();
    await page.waitForFunction(() =>
      document.querySelector("#app-build").textContent &&
      document.querySelector("#offline-status").textContent.includes("Ready"),
    undefined, { timeout: 5000 });
    assert.ok(cold.shellBytes <= 1024 * 1024, "Offline shell exceeded 1 MiB");
    assert.ok(
      cold.usableMs < 2000 && warm.usableMs < 500,
      JSON.stringify({ cold, warm }),
    );
    assert.ok(cold.shellBytes > 0 && cold.shellBytes === warm.shellBytes);
    console.log(
      "Uncontrolled / controlled launch",
      JSON.stringify({ cold, warm }),
    );
    const before = await page.locator("#device-id").textContent();
    await page.evaluate(async () => {
      const cache = await caches.open((await caches.keys())[0]);
      await cache.put("./icon-192.png", new Response("corrupt"));
    });
    await page.locator("#settings").click();
    await page.locator("#repair").click();
    await page.getByText("Ready to open offline.", { exact: true }).waitFor();
    assert.ok(
      await page.evaluate(
        async () =>
          (await (await caches.match("./icon-192.png")).blob()).size > 100,
      ),
    );
    await page.locator("#close").click();
    await page.waitForFunction(() => !history.state?.view);
    console.log("Passed corrupt-present offline asset detection and repair.");
    await page.evaluate(async () => {
      const [name] = await caches.keys();
      const cache = await caches.open(name);
      if (!(await cache.delete("./icon-192.png")))
        throw Error("Missing fixture icon");
    });
    await page.locator("#settings").click();
    await page.locator("#repair").waitFor();
    await capturePhone(page, "repair");
    // A missing asset cannot silently load a different revision from the edge.
    await page.evaluate(async () => {
      const cache = await caches.open((await caches.keys())[0]);
      await cache.delete("./chat.css");
    });
    await checkRuntime("MT-PWA-027", "browser_runtime", async () => {
      staleStyle = true;
      try {
        assert.equal(
          await page.evaluate(async () => {
            try {
              return (await fetch("./chat.css")).ok;
            } catch {
              return false;
            }
          }),
          false,
        );
        await page.locator("#repair").click();
        await page.getByText(/Offline setup failed/).waitFor();
        assert.equal(
          await page.evaluate(async () => !!(await caches.match("./chat.css"))),
          false,
        );
      } finally {
        staleStyle = false;
      }
      await page.locator("#repair").click();
      await page.getByText("Ready to open offline.", { exact: true }).waitFor();
      assert.ok(
        await page.evaluate(async () => !!(await caches.match("./icon-192.png"))),
      );
    });
    await capturePhone(page, "repaired");
    assert.ok(before.trim());
    const sibling = await rollout.newPage();
    await sibling.goto(origin + "/mesh-talk/pwa/");
    await sibling.locator("#scan").waitFor();
    await page.evaluate(async () => {
      const old = await caches.open((await caches.keys())[0]);
      await old.delete("./icon-512.png");
      const icon = await old.match("./icon-192.png");
      await old.put("./icon-192.png", new Response("invalid", { headers: icon.headers }));
    });
    nextBuild = true;
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await page.locator("#update-banner").waitFor();
    await page.locator("#apply-update").waitFor();
    assert.deepEqual(updateReads.sort(), ["chat.css", "icon-192.png", "icon-512.png", "index.html"]);
    assert.notEqual(await page.evaluate(async () => (await fetch("./chat.css")).text()), changedStyle);
    console.log("Incremental upgrade requests", updateReads);
    await page.locator("#apply-update").click();
    await page.getByText(/Close other Mesh Talk/).waitFor();
    await sibling.close();
    await page.locator("#invitation").evaluate((el) => (el.value = "editing"));
    await page.locator("#apply-update").click();
    await page.getByText(/Finish editing/).waitFor();
    await page.locator("#invitation").evaluate((el) => (el.value = ""));
    await page.locator("#close").click();
    await page.locator("#upgrade").click();
    await page
      .locator("#app-build")
      .filter({ hasText: "next-" })
      .waitFor({ state: "attached" });
    await page.locator("#scan").waitFor();
    assert.equal(await page.locator("#device-id").textContent(), before);
    assert.equal((await page.evaluate(() => caches.keys())).length, 1);
    assert.equal(await page.evaluate(async () => (await fetch("./chat.css")).text()), changedStyle);
    console.log("Passed guarded multi-window upgrade and retained device.");
    await rollout.setOffline(true);
    await page.reload();
    await page.locator("#scan").waitFor();
    assert.equal(await page.locator("#device-id").textContent(), before);
    console.log(
      "Passed offline asset repair, offline restart and device identity recovery.",
    );

    // Evict the active homepage just as the server changes revisions.
    // The recovery page itself keeps the old worker alive. A successful
    // update check alone cannot release it or prove a complete install.
    await rollout.setOffline(false);
    const editor = await rollout.newPage();
    await editor.goto(origin + "/mesh-talk/pwa/");
    await editor.locator("#scan").waitFor();
    await editor.locator("#invitation").evaluate((el) => (el.value = "editing"));
    const previous = await page.evaluate(async () => {
      const [name] = await caches.keys();
      if (!(await (await caches.open(name)).delete("./")))
        throw Error("Missing cached homepage");
      return name;
    });
    nextBuild = false;
    staleStyle = true;
    await page.reload();
    await page.getByText(/Couldn.t download a complete version/).waitFor();
    assert.deepEqual(await page.evaluate(() => caches.keys()), [previous]);
    staleStyle = false;
    await page.locator("#restore").click();
    await page.getByText(/Close other Mesh Talk tabs/).waitFor();
    assert.equal(await editor.locator("#invitation").inputValue(), "editing");
    assert.equal(await page.evaluate(async () =>
      (await navigator.serviceWorker.ready).waiting?.state), "installed");
    await editor.close();
    await page.locator("#restore").click();
    await page.locator("#scan").waitFor();
    assert.equal(page.url(), origin + "/mesh-talk/pwa/");
    assert.equal(await page.locator("#device-id").textContent(), before);
    await page.waitForFunction(() =>
      document.querySelector("#offline-status").textContent.includes("Ready"));
    assert.equal(await page.evaluate(async (old) => (await caches.keys()).includes(old), previous), false);
    await rollout.setOffline(true);
    await page.reload();
    await page.locator("#scan").waitFor();
    assert.equal(await page.locator("#device-id").textContent(), before);
    console.log("Passed failed rollout, guarded recovery activation and same-device offline restart.");
  } finally {
    await rollout.close();
  }
  const { verifyShell } = await import("../validation/pwa-shell.mjs");
  if (useWebKit) await verifyWebKitNotices(browser, contextOptions, origin);
  await verifyShell(browser, contextOptions, origin, useWebKit);
  if (process.env.PWA_RUNTIME_REPORT && !useWebKit) {
    const { checkMobileControls } = await import("../validation/pwa-mobile.mjs");
    await checkMobileControls(browser, join(dir, "site"));
  }
  await checkRuntime("MT-PWA-009", "browser_runtime", async () => {
    for (const blocked of ["IndexedDB", "Web Locks", "Web Crypto"]) {
      const restricted = await browser.newContext(contextOptions);
      try {
        await restricted.addInitScript((name) => {
          const [owner, key] =
            name === "Web Crypto"
              ? [window, "crypto"]
              : name === "IndexedDB"
                ? [window, "indexedDB"]
                : [navigator, "locks"];
          Object.defineProperty(owner, key, { value: undefined });
        }, blocked);
        const page = await restricted.newPage();
        await page.setViewportSize({ width: 320, height: 568 });
        await page.goto(origin + "/mesh-talk/pwa/");
        await page.locator("#retry-launch").waitFor();
        await capturePhone(page, "blocked-" + blocked.replaceAll(" ", "-"));
        await page
          .getByText("This browser session blocks " + blocked + ".", {
            exact: false,
          })
          .waitFor();
        assert.equal(await page.locator("#pair").isVisible(), false);
        assert.equal(await page.locator("#pair button").isEnabled(), false);
        assert.equal(
          await page.locator("#device-id").textContent(),
          "Unavailable",
        );
      } finally {
        await restricted.close();
      }
    }
  });
  const legacy = await browser.newContext(contextOptions);
  try {
    await legacy.addInitScript(() => {
      const original = SubtleCrypto.prototype.generateKey;
      SubtleCrypto.prototype.generateKey = function (algorithm, ...args) {
        if ((algorithm.name ?? algorithm) === "X25519")
          return Promise.reject(
            new DOMException("Unsupported", "NotSupportedError"),
          );
        return original.call(this, algorithm, ...args);
      };
    });
    const page = await legacy.newPage();
    await page.goto(origin + "/mesh-talk/pwa/");
    await page
      .getByText(/Use a browser with native Ed25519 and X25519/)
      .waitFor();
    assert.equal(await page.locator("#pair").isVisible(), false);
    assert.equal(await page.locator("#device-id").textContent(), "Unavailable");
  } finally {
    await legacy.close();
  }
  const damaged = await browser.newContext(contextOptions);
  try {
    const page = await damaged.newPage();
    await page.addInitScript(() => {
      const generate = SubtleCrypto.prototype.generateKey;
      SubtleCrypto.prototype.generateKey = async function (...args) {
        SubtleCrypto.prototype.generateKey = generate;
        await new Promise((resolve) => {
          window.resumeKeyCreation = resolve;
        });
        return generate.apply(this, args);
      };
    });
    await page.goto(origin + "/mesh-talk/pwa/");
    await page.waitForFunction(() => !!window.resumeKeyCreation);
    assert.ok(await page.locator("#launch > svg").isVisible());
    // Icon rules arriving with the chat stylesheet must not outline the
    // gradient ellipses or resize nested SVGs on the launch frame.
    assert.equal(await page.locator("#launch ellipse").first().evaluate(
      (el) => getComputedStyle(el).stroke,
    ), "none");
    assert.ok(await page.locator("main").isHidden());
    assert.equal(await page.locator("#settings").isDisabled(), true);
    await page.evaluate(() => window.resumeKeyCreation());
    await page.locator("#launch").waitFor({ state: "hidden" });
    await page.locator("#settings").click();
    await page.getByText("Ready to open offline.", { exact: true }).waitFor();
    await page.evaluate(async () => {
      const { openDatabase } = await import("./device.js");
      const db = await openDatabase();
      try {
        await new Promise((resolve, reject) => {
          const tx = db.transaction("identity", "readwrite");
          const store = tx.objectStore("identity");
          const read = store.get("local");
          read.onsuccess = () => {
            read.result.signing.privateKey = null;
            store.put(read.result, "local");
          };
          tx.oncomplete = resolve;
          tx.onabort = () => reject(tx.error);
        });
      } finally {
        db.close();
      }
    });
    await page.reload();
    await page.getByText(/Device keys unavailable/).waitFor();
    assert.equal(await page.locator("#pair").isVisible(), false);
    assert.equal(await page.locator("#device-id").textContent(), "Unavailable");
  } finally {
    await damaged.close();
  }
  let upstreamPort;
  let dropReconnect = false;
  let submitStatus = 0;
  let httpUnavailable = false;
  let challengeStatus = 0;
  let enrollRequests = 0;
  let browserExchanges = 0;
  let missingRecipient = false;
  const alteredReplies = new Map();
  let loseNextConfirmation = true;
  let directoryGate, directoryStatus;
  const gatewayServer = createServer(tls, async (req, res) => {
    if (directoryStatus && req.method === "POST" && req.url === "/v1/contacts") {
      res.writeHead(directoryStatus, { "Access-Control-Allow-Origin": origin }).end();
      return;
    }
    if (directoryGate && req.method === "POST" && req.url === "/v1/contacts") {
      const gate = directoryGate;
      // A background refresh can start after the test sees an enabled button
      // but before Playwright completes its hit test. Only hold the manual read.
      if (!gate.manual || !(await page.locator("#reload-contacts").evaluate(
        button => button.hasAttribute("data-automatic"),
      ))) await gate.promise;
    }
    if (["/v1/submit", "/v1/pull"].includes(req.url)) browserExchanges++;
    if (req.method === "POST" && req.url === "/v1/enroll") enrollRequests++;
    if (
      req.method === "POST" &&
      req.url === "/v1/challenge" &&
      challengeStatus
    ) {
      res
        .writeHead(challengeStatus, { "Access-Control-Allow-Origin": origin })
        .end();
      return;
    }
    if (
      missingRecipient &&
      req.url === "/v1/recipient" &&
      req.method === "POST"
    ) {
      res.writeHead(404, { "Access-Control-Allow-Origin": origin }).end();
      return;
    }
    if (
      submitStatus &&
      req.url === "/v1/account-chat" &&
      req.method === "POST"
    ) {
      res
        .writeHead(submitStatus, { "Access-Control-Allow-Origin": origin })
        .end();
      return;
    }
    if (
      dropReconnect &&
      req.url === "/v1/account-chat" &&
      req.method === "POST"
    ) {
      dropReconnect = false;
      req.socket.destroy();
      return;
    }
    if (httpUnavailable) {
      req.socket.destroy();
      return;
    }
    const upstream = request(
      {
        hostname: "127.0.0.1",
        port: upstreamPort,
        path: req.url,
        method: req.method,
        headers: req.headers,
      },
      async (reply) => {
        if (
          loseNextConfirmation &&
          req.url === "/v1/enroll" &&
          req.method === "POST" &&
          reply.statusCode === 200
        ) {
          loseNextConfirmation = false;
          reply.resume();
          res.writeHead(503, { "Access-Control-Allow-Origin": origin }).end();
          return;
        }
        // Only the test fixture registers transforms. Match the request
        // against those routes without using its URL as a callable key.
        const alter = [...alteredReplies].find(([route]) => route === req.url)?.[1];
        if (alter && req.method !== "OPTIONS" && reply.statusCode === 200) {
          const chunks = [];
          for await (const chunk of reply) chunks.push(chunk);
          const body = JSON.stringify(alter(JSON.parse(Buffer.concat(chunks))));
          res
            .writeHead(200, {
              ...reply.headers,
              "content-length": Buffer.byteLength(body),
            })
            .end(body);
          return;
        }
        res.writeHead(reply.statusCode, reply.headers);
        reply.pipe(res);
      },
    );
    upstream.on("error", () => res.writeHead(502).end());
    req.pipe(upstream);
  });
  let desktopEvents = 0;
  forwardUpgrade(
    gatewayServer,
    () => (httpUnavailable ? 0 : upstreamPort),
    () => desktopEvents++,
  );
  const gateway = await listen(gatewayServer);
  let lines;
  const nextMatch = (pattern) => readMatch(lines, pattern);
  const endpoint =
    process.env.PWA_TEST_OFFICE === "1"
      ? await (
          await import("../validation/pwa-office-fixture.mjs")
        ).prepareOffice(tls, listen)
      : null;
  const root = execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "ec",
      "-pkeyopt",
      "ec_paramgen_curve:P-256",
      "-nodes",
      "-days",
      "1",
      "-subj",
      "/CN=Mesh Talk Phone CA (desktop.local)",
      "-addext",
      "basicConstraints=critical,CA:TRUE,pathlen:0",
      "-addext",
      "keyUsage=critical,keyCertSign,cRLSign",
      "-keyout",
      join(dir, "root.key"),
      "-outform",
      "DER",
    ],
    { stdio: ["ignore", "pipe", "ignore"] },
  );
  const digest = createHash("sha256").update(root).digest("hex");
  const lanKeys = generateKeyPairSync("ed25519");
  if (endpoint) endpoint.lanKeys = lanKeys;
  // Cargo can replace the debug binary between launches, including with a
  // different test KDF. Restart this profile with its original executable.
  const executable =
    process.platform === "win32" ? "mesh-talk-node.exe" : "mesh-talk-node";
  const gatewayBinary = join(dir, executable);
  await copyFile(
    resolve(process.env.MESH_TALK_NODE || join("target", "debug", executable)),
    gatewayBinary,
  );
  async function discoveryPort() {
    const socket = createSocket("udp4");
    socket.bind(0, "127.0.0.1");
    await once(socket, "listening");
    const port = socket.address().port;
    await new Promise((done) => socket.close(done));
    return port;
  }
  async function listenerInfo(output) {
    const listener = await readMatch(
      output,
      /^node ([0-9a-f]{32} listening on tcp\/\d+), discovery udp\//,
    );
    return listener.split(" listening on tcp/");
  }
  let gatewayDiscovery, gatewayListener;
  async function startGateway() {
    gatewayDiscovery = await discoveryPort();
    child = spawn(
      gatewayBinary,
      [
        "--name",
        "Browser test",
        // Independent sibling history reception requires explicit bridge
        // discovery on the paired desktop, including after a restart.
        ...(process.env.PWA_TEST_NATIVE_OFFICE === "1" ? ["--bridge-discovery"] : []),
        "--keystore",
        join(dir, "profile/device"),
        "--password",
        "test-only",
        "--discovery-port",
        String(gatewayDiscovery),
        "--pwa-port",
        "0",
        "--pwa-url",
        gateway,
        "--pwa-origin",
        origin + "," + previewOrigin,
      ],
      {
        stdio: ["pipe", "pipe", "inherit"],
        env: {
          ...process.env,
          MESH_TALK_PWA_OFFICES: JSON.stringify(
            endpoint
              ? [
                  { url: endpoint.office, key: endpoint.key },
                  {
                    url: "https://desktop.local:8878",
                    key: lanKeys.publicKey
                      .export({ type: "spki", format: "der" })
                      .subarray(-32)
                      .toString("hex"),
                    root: digest + "." + root.toString("base64url"),
                  },
                ]
              : [],
          ),
        },
      },
    );
    exited = once(child, "exit");
    lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    upstreamPort = Number(
      await nextMatch(/browser gateway listening on 127\.0\.0\.1:(\d+)/),
    );
    gatewayListener = await listenerInfo(lines);
  }
  await startGateway();
  async function invite() {
    child.stdin.write("/pwa-invite\n");
    return nextMatch(/^(\{.*\})$/);
  }
  const invitation = await invite();
  const context = await browser.newContext({
    ...contextOptions,
    userAgent: useWebKit
      ? "Mozilla/5.0 (iPad; CPU OS 18_5 like Mac OS X) AppleWebKit/605.1.15"
      : "Mozilla/5.0 (Linux; Android 14) Chrome/140.0 Mobile",
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });
  context.setDefaultTimeout(15000);
  const page = await context.newPage();
  await page.goto(origin + "/mesh-talk/pwa/");
  const errors = [];
  page.on("pageerror", (error) => {
    // WebKit also reports deliberate HTTPS fixture disconnects to pageerror.
    if (!error.message.includes("due to access control checks"))
      errors.push(error.message);
  });
  const capture = (name) => capturePhone(page, name);
  await page.locator("#pair button:enabled").waitFor({ state: "attached" });
  if (process.env.PWA_TEST_OFFICE === "1") {
    const { verifyIndependentAvailability } = await import("../validation/pwa-availability.mjs");
    await verifyIndependentAvailability(page, dir);
  }
  await capture("link");
  if (useWebKit) {
    const install = await page.locator("#install-tip summary").boundingBox();
    const scan = await page.locator("#scan").boundingBox();
    assert.ok(install && scan && install.y + install.height <= scan.y);
    assert.ok(scan.y + scan.height <= page.viewportSize().height);
    assert.ok(await page.locator("#qr-drop").isHidden());
  }
  await page.locator("#install-tip summary").click();
  await capture("install");
  await page.locator("#install-tip summary").click();
  // Cancel before permission resolves, then exercise the denied path.
  await page.evaluate(() => {
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getUserMedia: () => new Promise(() => {}) },
    });
  });
  await checkRuntime("MT-PWA-010", "browser_runtime", async () => {
    await page.locator("#scan").tap();
    await page.locator("#camera").waitFor();
    await capture("camera");
    await page.goBack();
    await page.locator("#camera").waitFor({ state: "hidden" });
    assert.equal(await page.evaluate(() => document.activeElement.id), "scan");
    await page.evaluate(() => {
      let attempts = 0;
      Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
        configurable: true,
        value: async () => {
          const name = attempts++ === 0 ? "NotAllowedError" : "NotFoundError";
          throw new DOMException("Camera unavailable", name);
        },
      });
    });
    await page.locator("#scan").click();
    await page
      .getByText(/Allow camera access in site or system settings/)
      .waitFor();
    await capture("denied");
    await page.locator("#retry-scan").click();
    await page.getByText(/No camera found/).waitFor();
    await page.locator("#stop-scan").click();
    await page.locator("#camera").waitFor({ state: "hidden" });
  });
  await page.evaluate(() => Reflect.deleteProperty(navigator, "mediaDevices"));
  await page.locator("#manual summary").click();
  await page.locator("#pair button").waitFor();
  assert.equal(await page.locator("#pair-status").textContent(), "");
  await capture("manual");
  async function submit(text) {
    await page.locator("#invitation").fill(text);
    await page.locator("#pair button").click();
  }
  httpUnavailable = true;
  await checkRuntime("MT-PWA-011", "browser_runtime", async () => {
    await submit(invitation);
    await page
      .getByText(/Could not reach the desktop gateway over HTTPS/)
      .waitFor();
    await capture("manual-error");
    assert.equal(loseNextConfirmation, true);
    httpUnavailable = false;
  });
  await checkRuntime("MT-PWA-011", "backend_runtime", async () => {
    assert.equal(enrollRequests, 0);
  });
  alteredReplies.set("/v1/challenge", (result) => ({
    ...result,
    signature: "00".repeat(64),
  }));
  await submit(invitation);
  await page.getByText(/Pairing failed.*Gateway identity changed/).waitFor();
  assert.equal(enrollRequests, 0);
  assert.equal(await page.locator("#pair-guide").isVisible(), false);
  alteredReplies.delete("/v1/challenge");
  const wrong = JSON.parse(invitation);
  wrong.code = "0".repeat(32);
  await submit(JSON.stringify(wrong));
  await page.getByText(/Pairing failed.*declined/).waitFor();
  await submit(invitation);
  await page.getByText(/Pairing failed/).waitFor();
  assert.equal(
    loseNextConfirmation,
    false,
    "the native node accepted before its response was lost",
  );
  // A previously issued desktop-browser identity must survive the upgrade,
  // a failed TLS path and a rejected invitation. Only explicit confirmation
  // with a fresh invitation may link this separate browser installation.
  await verifyDesktopRecovery(browser, contextOptions, origin, gateway,
    JSON.parse(invitation), invite, () => enrollRequests);
  const port = await discoveryPort();
  peer = spawn(
    gatewayBinary,
    [
      "--name",
      "Recipient",
      "--bridge-discovery",
      "--keystore",
      join(dir, "recipient/device"),
      "--password",
      "test-only",
      "--discovery-port",
      String(port),
    ],
    { stdio: ["pipe", "pipe", "inherit"] },
  );
  peerExit = once(peer, "exit");
  const peerOutput = createInterface({ input: peer.stdout });
  const observed = new Map();
  const switchMessages = [];
  peerOutput.on("line", (line) => {
    for (const text of [
      "First signed message",
      "Second signed message",
      "Message queued in another tab",
      "Offline restart recovery",
      "Relaunch online",
      "Offline custody via public office",
      ...switchMessages,
      "Return via paired computer",
      "Paused preflight denied",
      "Direct native office delivery",
      "Automatic office retry",
      "Confirmed legacy change",
    ])
      if (line.includes(text))
        observed.set(text, (observed.get(text) || 0) + 1);
  });
  const peerLines = peerOutput[Symbol.asyncIterator]();
  const recipient = await listenerInfo(peerLines);
  const [recipientId] = recipient;
  function probe(node, udp) {
    if (node.stdin.writable) node.stdin.write("/probe 127.0.0.1:" + udp + "\n");
  }
  async function discoverListener(node, output, udp, [id, tcp], name) {
    // Directory entries can refer to an office or an old listener after a
    // restart. Wait for the signed loopback route of this process.
    probe(node, udp);
    const poll = setInterval(() => node.stdin.write("/peers\n"), 250);
    try {
      await readMatch(
        output,
        new RegExp("^peer (" + id + ") " + name + " 127\\.0\\.0\\.1:" + tcp + "$"),
      );
    } finally {
      clearInterval(poll);
    }
  }
  async function discoverRecipient() {
    await discoverListener(child, lines, port, recipient, "Recipient");
  }
  await discoverRecipient();
  const replacement = await invite();
  assert.notEqual(JSON.parse(replacement).code, JSON.parse(invitation).code);
  const { code, account: owner, source } = JSON.parse(replacement);
  const encode = (bytes) => Buffer.from(bytes).toString("hex");
  const qr =
    origin +
    "/mesh-talk/pwa/#link=" +
    [
      code,
      encode(owner),
      encode(source.ed25519_pub),
      encode(source.x25519_pub),
      gateway,
    ].join(".");
  await page.goto("about:blank");
  const leaf = new X509Certificate(tls.cert);
  const hash = createHash("sha256").update(leaf.raw).digest("hex");
  const start = Date.parse(leaf.validFrom) / 1000;
  const end = Date.parse(leaf.validTo) / 1000;
  const hint = page.locator("#gateway-certificate");
  const requests = [];
  page.on("request", (request) => {
    if (request.url().startsWith(gateway + "/")) requests.push(request);
  });
  async function scanWith(suffix) {
    await page.goto("about:blank");
    await page.goto(qr + suffix);
  }
  // A separate LAN identity uses the same signed challenge as the real gateway.
  const local = "https://desktop.local:8877";
  const lanQR =
    qr.replace(gateway, local) +
    `&tls=1.u.${start}.${end}.${hash}&ca=${digest}.${root.toString("base64url")}&to=${recipientId}`;
  const setup = page.locator("#root-setup");
  const lanRequests = [];
  page.on("request", (request) => {
    if (request.url().startsWith(local + "/")) lanRequests.push(request.url());
  });
  const countBefore = enrollRequests;
  await page.goto(lanQR.replace(digest, "0".repeat(64)));
  await page
    .locator("#pair-status")
    .getByText(/Invalid desktop invitation/)
    .waitFor();
  assert.ok(await setup.isHidden());
  await page.goto("about:blank");
  await page.goto(origin + "/mesh-talk/pwa/");
  // Feed real QR pixels to the app worker. Only the camera hardware is stubbed.
  async function scanFrame(link) {
    await page.evaluate(async (markup) => {
      const frame = new Image();
      frame.src =
        "data:image/svg+xml;charset=utf-8," + encodeURIComponent(markup);
      await frame.decode();
      const video = document.querySelector("#camera video");
      let stopped = 0;
      Object.defineProperty(navigator, "mediaDevices", {
        value: {
          getUserMedia: async () => ({
            getTracks: () => [
              {
                stop: () => {
                  stopped++;
                },
              },
            ],
          }),
        },
      });
      Object.defineProperties(video, {
        srcObject: { value: null, writable: true },
        videoWidth: { value: frame.width },
        videoHeight: { value: frame.height },
        play: { value: async () => {} },
      });
      const draw = CanvasRenderingContext2D.prototype.drawImage;
      CanvasRenderingContext2D.prototype.drawImage = function (
        source,
        ...args
      ) {
        return draw.call(this, source === video ? frame : source, ...args);
      };
      window.stoppedTracks = () => stopped;
    }, phoneCode(link).markup);
    await page.locator("#scan").click();
  }
  await scanFrame(lanQR);
  await page.locator("#scan-host:visible").waitFor();
  assert.equal(await page.evaluate(() => window.stoppedTracks()), 1);
  assert.ok(await page.locator("#camera").isHidden());

  await setup.waitFor();
  assert.equal(page.url(), origin + "/mesh-talk/pwa/");
  assert.equal(lanRequests.length, 0);
  // The isolated test node listens on localhost. Map only this document's
  // fictitious mDNS challenge to the real HTTPS fixture, including preflight.
  await page.evaluate(
    ({ local, gateway }) => {
      const send = window.fetch.bind(window);
      window.fetch = (input, init) =>
        send(
          String(input) === local + "/v1/challenge"
            ? gateway + "/v1/challenge"
            : input,
          init,
        );
    },
    { local, gateway },
  );
  httpUnavailable = true;
  await page.locator("#pair button").click();
  await setup.locator("a").waitFor();
  assert.equal(await setup.locator("input").count(), 0);
  assert.equal(
    (await setup.locator("code").innerText()).replaceAll(" ", "").toLowerCase(),
    digest,
  );
  assert.equal(
    await setup.locator("select").inputValue(),
    useWebKit ? "ios" : "android",
  );
  await setup
    .getByText(useWebKit ? /Profile Downloaded/ : /CA certificate/)
    .first()
    .waitFor();
  await capture("root");
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    setup.locator("a").click(),
  ]);
  assert.equal(download.suggestedFilename(), "Mesh-Talk-Phone-CA.cer");
  assert.deepEqual(await readFile(await download.path()), root);
  await setup.locator("select").selectOption(useWebKit ? "android" : "ios");
  await setup
    .getByText(useWebKit ? /CA certificate/ : /Profile Downloaded/)
    .first()
    .waitFor();
  await setup.locator("button").click();
  await page.locator("#pair button:enabled").waitFor();
  assert.equal(enrollRequests, countBefore);
  httpUnavailable = false;
  await page.evaluate(() => {
    const now = Date.now();
    Date.now = () => now + 121000;
  });
  await checkRuntime("MT-PWA-013", "browser_runtime", async () => {
    await setup.locator("button").click();
    // The certificate guidance also mentions scanning another code.
    await setup.getByRole("status").filter({ hasText: /Scan a fresh code/ }).waitFor();
    assert.ok(await page.locator("#pair button").isHidden());
    assert.ok(await setup.locator("a").isVisible());
  });
  await checkRuntime("MT-PWA-013", "backend_runtime", async () => {
    assert.equal(enrollRequests, countBefore);
    assert.equal(lanRequests.length, 0);
  });
  await capture("expired");
  await page.evaluate(() =>
    Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
      configurable: true,
      value: () => new Promise(() => {}),
    }),
  );
  await setup.getByRole("button", { name: "Scan a new code" }).click();
  await page.locator("#stop-scan").click();
  await page.waitForFunction(() => !history.state?.sheet);
  await page.locator("#scan").waitFor();
  assert.ok(await setup.isHidden());
  requests.length = 0;
  console.log(
    "Passed managed LAN QR, tamper rejection, no typing, local DER download, OS guidance, signed recheck and expiry without enrollment.",
  );
  await scanWith("");
  await page.locator("#scan-host:visible").waitFor();
  assert.ok(await hint.isHidden());
  await scanWith("&tls=none");
  await hint.getByText(/no server certificate details/).waitFor();
  await scanWith("&tls=1.u.1.2." + hash);
  await hint.getByText(/expired/).waitFor();
  await capture("invalid-cert");
  await scanWith(`&tls=1.v.${end}.${end + 1}.${hash}`);
  await hint.getByText(/not valid yet/).waitFor();
  await scanWith(`&tls=1.v.${start}.${end}.${hash}`);
  await hint.locator("summary").click();
  await hint.getByText(/checks independently/).waitFor();
  await scanWith("&tls=1.v.2.1." + hash);
  await page
    .locator("#pair-status")
    .getByText(/Invalid desktop invitation/)
    .waitFor();
  assert.ok(await hint.isHidden());
  await page.goto("about:blank");
  await page.goto(
    await readPhoneCode(page, qr + `&tls=1.u.${start}.${end}.${hash}`),
  );
  await hint.getByText(/could not verify HTTPS/).waitFor();
  await hint.locator("summary").click();
  await checkRuntime("MT-PWA-012", "browser_runtime", async () => {
    assert.equal(
      (await hint.locator("code").innerText()).replaceAll(" ", "").toLowerCase(),
      hash,
    );
    await hint.locator("summary").click();
    assert.equal(requests.length, 0);
    await page.locator("#scan-host:visible").waitFor();
    assert.equal(page.url(), origin + "/mesh-talk/pwa/");
    assert.ok((await page.locator("#scan-host").innerText()).includes(gateway));
    assert.equal(await page.locator("#invitation").inputValue(), "");
  });
  await capture("confirm");
  const before = enrollRequests;
  httpUnavailable = true;
  await page.locator("#pair button").click();
  const guide = page.locator("#pair-guide");
  await guide.waitFor();
  assert.equal(await guide.locator("a").getAttribute("href"), gateway + "/");
  assert.ok(!(await guide.innerText()).includes(code));
  await guide.locator("summary").click();
  assert.equal(
    await guide.locator("select").inputValue(),
    useWebKit ? "ios" : "android",
  );
  await guide.locator("select").selectOption("ios");
  await guide.getByText(/Certificate Trust Settings/).waitFor();
  await capture("certificate");
  await guide.locator("select").selectOption("android");
  await guide.getByText(/Trusted credentials/).waitFor();
  await checkRuntime("MT-PWA-014", "browser_runtime", async () => {
    httpUnavailable = false;
    challengeStatus = 200;
    await page.locator("#pair button").click();
    await guide.getByText(/HTTPS responded.*200/).waitFor();
    assert.equal(await guide.locator("select").count(), 0);
    challengeStatus = 429;
    await page.locator("#pair button").click();
    await guide.getByText(/HTTPS responded.*429/).waitFor();
    await capture("throttled");
    assert.equal(await guide.locator("select").count(), 0);
  });
  await checkRuntime("MT-PWA-014", "backend_runtime", async () => {
    assert.equal(enrollRequests, before);
  });
  challengeStatus = 0;
  const waiting = await context.newPage();
  await waiting.goto(origin + "/mesh-talk/pwa/");
  await waiting.locator("#scan").waitFor();
  await page.bringToFront();
  const directory = page.waitForRequest(
    (r) => r.url() === gateway + "/v1/contacts" && r.method() === "POST",
  );
  await page.locator("#pair button").click();
  const linked = page.getByText("Paired computer · " + gateway, {
    exact: true,
  });
  const contact = page
    .locator("#contacts button")
    .filter({ hasText: "Recipient" });
  await checkRuntime("MT-PWA-001", "browser_runtime", async () => {
    await contact.waitFor();
    assert.equal(
      await page.locator("#choose input:not([type=search])").count(),
      0,
    );
  });
  const welcome = page.locator("#network-welcome");
  if (endpoint) {
    await welcome.waitFor();
    assert.equal(await page.locator("#welcome-counts").textContent(), "1 computer · 2 suggested offices");
    await page.locator("#review-network").click();
    await page.locator("#network-summary summary").click();
    const addresses = page.locator("#network-addresses bdi");
    assert.deepEqual((await addresses.allTextContents()).sort(), [
      new URL(gateway).host, new URL(endpoint.office).host, "desktop.local:8878",
    ].sort());
    await page.locator("#network-roots summary").waitFor();
    assert.equal(await page.locator("#network-roots a").count(), 1);
    // The public Worker starts later and the synthetic LAN host is offline.
    // Neither failure should hide the verified desktop or disclose a grant.
    const verifyNetwork = page.locator("#verify-network");
    const unavailable = "https://desktop.local:8878/**";
    await page.route(unavailable, (route) => route.abort());
    await verifyNetwork.click({ timeout: 5000 });
    await page.locator("#network-result").filter({ hasText: "Verified 1 / 3" }).waitFor();
    await page.unroute(unavailable);
    assert.equal(endpoint.unverifiedRequests, 0);
    assert.deepEqual(
      await page.locator("#network-addresses li").evaluateAll((rows) =>
        rows.map((row) => [row.querySelector("bdi").textContent, row.querySelector("span").textContent]).sort(),
      ),
      [[new URL(gateway).host, "Verified"], [new URL(endpoint.office).host, "Check connection"], ["desktop.local:8878", "Check connection"]].sort(),
    );
    await page.locator("#close").click();
    await welcome.waitFor({ state: "hidden" });
    assert.equal(await addresses.count(), 0);
    await page.waitForFunction(() => history.state?.view !== "details");
  } else assert.ok(await welcome.isHidden());
  await capture("choose");
  const search = page.locator("#chat-search");
  await page.locator("#people-tab").click();
  await contact.waitFor();
  await capture("contacts-tab");
  await search.fill("rECipi");
  // A delayed manual refresh must leave local search, unread and the
  // verified row usable. One response must not replace an unchanged row.
  await page.locator("#reload-contacts:enabled").waitFor();
  const verifiedRow = await contact.elementHandle();
  directoryGate = Promise.withResolvers();
  directoryGate.manual = true;
  try {
    const blocked = page.waitForRequest(
      (r) => r.url() === gateway + "/v1/contacts" && r.method() === "POST",
    );
    await page.locator("#reload-contacts").click();
    await blocked;
    assert.ok(await page.locator("#reload-contacts").isDisabled());
    assert.equal(await page.locator("#reload-contacts").getAttribute("data-automatic"), null);
    assert.ok(await contact.isEnabled());
    await search.fill("not-a-known-contact");
    assert.ok(await page.locator("#no-results").isVisible());
    await search.fill("rECipi");
    await page.locator("#chats-tab").click();
    await page.locator('[data-scope="unread"]').click();
    assert.ok(await page.locator("#scope-empty").isVisible());
    await page.locator('[data-scope="all"]').click();
    await page.locator("#people-tab").click();
    await contact.click({ trial: true });
  } finally {
    directoryGate.resolve();
    directoryGate = undefined;
  }
  await page.locator("#reload-contacts:enabled").waitFor();
  await contact.waitFor();
  assert.ok(await contact.evaluate((row, before) => row === before, verifiedRow));
  await verifiedRow.dispose();
  await page.locator("#prefs-tab").click();
  await page.locator("#preferences").waitFor();
  await page
    .locator("#settings-build")
    .filter({ hasText: /Build .+/ })
    .waitFor();
  assert.equal(
    await page.locator("#settings-build").textContent(),
    await page.locator("#app-build").textContent(),
  );
  await capture("settings-tab");
  await page.locator('[data-detail="notifications"]').click();
  await page.locator("#notifications").waitFor();
  assert.equal(await page.locator("#details-title").textContent(), "Notifications");
  assert.equal(await page.locator("#notify-switch").getAttribute("aria-checked"), "false");
  assert.ok(await page.locator("#notify-test").isHidden());
  await page.locator("#close").click();
  await page.waitForFunction(() => history.state?.view !== "details");
  const cycles = Number(process.env.PWA_TEST_TAB_CYCLES ?? 6);
  assert.ok(Number.isInteger(cycles) && cycles >= 6 && cycles <= 1000);
  const navigation = await page.evaluate(async (cycles) => {
    const initial = document.getElementsByTagName("*").length;
    const positions = () => [...document.querySelectorAll("#destinations button")]
      .map((button) => button.getBoundingClientRect().x).join(",");
    const initialPositions = positions();
    const delays = [];
    for (let turn = 0; turn < cycles * 3; turn++) {
      const start = performance.now();
      document.querySelectorAll("#destinations button")[turn % 3].click();
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
      if (positions() !== initialPositions) throw Error("Destination targets shifted");
      delays.push(performance.now() - start);
    }
    return {
      extraNodes: document.getElementsByTagName("*").length - initial,
      worstMs: Math.round(Math.max(...delays)),
    };
  }, cycles);
  console.log("Repeated tab changes", cycles * 3, JSON.stringify(navigation));
  assert.equal(navigation.extraNodes, 0);
  assert.ok(navigation.worstMs < 300);
  const priorDevice = await page.locator("#device-id").textContent();
  await page.evaluate(async () => {
    const cache = await caches.open((await caches.keys())[0]);
    if (!(await cache.delete("./icon-192.png")))
      throw Error("Missing cached app icon");
  });
  await page.locator('[data-detail="app-updates"]').click();
  await page.locator("#repair").waitFor();
  await page.locator("#repair").click();
  await page.getByText("Ready to open offline.", { exact: true }).waitFor();
  assert.equal(await page.locator("#device-id").textContent(), priorDevice);
  await page.locator("#close").click();
  await page.waitForFunction(() => history.state?.view !== "details");
  assert.equal(await page.locator("#text-switch, #large-text").count(), 0);
  assert.ok(await page.locator("#new-chat").isHidden());
  const scaled = await page.addStyleTag({
    content: ":root { font-size:120% }",
  });
  await capture("settings-scaled");
  await scaled.evaluate((node) => node.remove());
  for (const id of ["nodes", "public-link"]) {
    await page.locator('[data-detail="' + id + '"]').click();
    await page
      .locator(id === "nodes" ? "#nodes li" : "#public-address")
      .first()
      .waitFor();
    await page.locator("#close").click();
    await page.waitForFunction(() => history.state?.view !== "details");
    assert.equal(await page.locator("#destinations [aria-current]").count(), 1);
  }
  await page.locator('[data-detail="device-settings"]').click();
  await linked.waitFor();
  await page.locator("#close").click();
  await page.waitForFunction(() => history.state?.view !== "details");
  await checkRuntime("MT-PWA-002", "browser_runtime", async () => {
    await page.locator("#people-tab").click();
    assert.equal(await search.inputValue(), "rECipi");
    await page.locator("#chats-tab").click();
    await page.locator("#new-chat").click();
    assert.equal(await search.inputValue(), "");
    assert.ok(await search.evaluate((el) => document.activeElement === el));
    await page.locator("#chats-tab").click();
    await search.fill("not-a-known-contact");
    await page.locator("#no-results").waitFor();
    assert.equal(await contact.isVisible(), false);
    await capture("no-match");
    await page.locator("#clear-search").click();
    assert.equal(await search.inputValue(), "");
    await contact.waitFor();
  });
  await search.fill("rECipi");
  await contact.waitFor();
  await search.fill("");
  const contactsRequest = await directory;
  assert.equal(
    await page.evaluate(
      async ({ url, body }) =>
        (
          await fetch(url, {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body,
          })
        ).status,
      { url: contactsRequest.url(), body: contactsRequest.postData() },
    ),
    403,
  );
  const identity = await page.locator("#device-id").textContent();
  await waiting.bringToFront();
  await waiting.evaluate(() =>
    window.dispatchEvent(
      new PageTransitionEvent("pageshow", { persisted: true }),
    ),
  );
  await waiting.locator("#contacts button").first().waitFor();
  await waiting.close();
  await page.bringToFront();
  directoryGate = Promise.withResolvers();
  try {
    const blocked = page.waitForRequest(
      (r) => r.url() === gateway + "/v1/contacts" && r.method() === "POST",
    );
    await page.reload();
    await blocked;
    await contact.waitFor();
    await page.locator("#launch").waitFor({ state: "hidden" });
    assert.equal(await page.locator("#contact-hint").getAttribute("data-cached"), "true");
    await contact.evaluate((row) => {
      window.initialRow = row;
      window.initialTop = row.getBoundingClientRect().top;
    });
  } finally {
    directoryGate.resolve();
    directoryGate = undefined;
  }
  await page.locator("#reload-contacts:enabled").waitFor({ state: "attached" });
  assert.equal(await contact.evaluate((row) =>
    row === window.initialRow && row.getBoundingClientRect().top === window.initialTop
  ), true);
  assert.equal(await page.locator("#device-id").textContent(), identity);
  assert.ok(await page.locator("#link").isHidden());
  if (endpoint) {
    assert.ok(await welcome.isHidden());
    // The signed directory arrives before selecting a conversation.
    await page.locator("#prefs-tab").click();
    await page.locator('[data-detail="nodes"]').click();
    const trust = page.locator("#network-roots details");
    await trust.locator("summary").click();
    assert.equal(await trust.count(), 1);
    assert.match(await trust.locator("summary").textContent(), /desktop\.local:8878/);
    assert.equal((await trust.locator("code").textContent()).replaceAll(" ", "").toLowerCase(), digest);
    assert.equal(await trust.locator("a").getAttribute("download"), "Mesh-Talk-desktop.local.cer");
    await page.locator("#close").click();
    await page.locator("#details").waitFor({ state: "hidden" });
    await page.locator("#network-roots a").waitFor({ state: "detached" });
    await page.waitForFunction(() => history.state?.view !== "details");
    await context.setOffline(true);
    await page.reload();
    await contact.waitFor();
    // An offline row shares the live selection lock, including failure cleanup.
    await contact.evaluate(async (button) => {
      const list = document.querySelector("#contacts");
      const request = navigator.locks.request;
      let attempts = 0;
      navigator.locks.request = function (name, ...args) {
        if (name !== "mesh-talk-pwa/submission" || !args[0]?.ifAvailable)
          return request.call(this, name, ...args);
        attempts++;
        return Promise.reject(Error("History read failed"));
      };
      try {
        const first = button.onclick();
        button.click();
        if (!list.inert) throw Error("Cached selection was not locked");
        await first;
        if (list.inert) throw Error("Cached selection did not unlock");
        if (attempts !== 1 || document.querySelector("#recipient-status").textContent !== "History read failed")
          throw Error("Cached selection duplicated or lost its read failure");
      } finally {
        navigator.locks.request = request;
      }
    });
    await page.locator("#prefs-tab").click();
    await page.locator('[data-detail="nodes"]').click();
    await trust.locator("summary").click();
    assert.equal((await trust.locator("code").textContent()).replaceAll(" ", "").toLowerCase(), digest);
    await page.locator("#close").click();
    await page.waitForFunction(() => history.state?.view !== "details");
    await context.setOffline(false);
  }
  await page.evaluate(async () => {
    const { readGateways } = await import("./recipient.js");
    const snapshot = await readGateways();
    if (!snapshot?.desktops?.length || !Array.isArray(snapshot.offices))
      throw Error("Missing independent gateway directory");
    const moved = await readGateways({
      owner: "another-desktop",
      revision: snapshot.revision,
    });
    if (!moved?.desktops?.length || moved.owner !== snapshot.owner)
      throw Error("A different desktop suppressed topology refresh");
    const again = await readGateways(snapshot);
    if (again?.revision !== snapshot.revision || again.desktops || again.offices)
      throw Error("Unchanged directory returned a full snapshot");
  });
  alteredReplies.set("/v1/gateways", (reply) => ({...reply, revision:"ff".repeat(32)}));
  try {
    assert.equal(await page.evaluate(async () => {
      const { readGateways } = await import("./recipient.js");
      try { await readGateways(); } catch (error) { return error.message; }
    }), "Invalid desktop directory");
  } finally { alteredReplies.delete("/v1/gateways"); }
  await page.locator("#people-tab").click();
  console.log("Passed nonce-bound gateway discovery and conditional refresh without a chat.");
  await checkRuntime("MT-PWA-015", "browser_runtime", async () => {
    // A background refresh may clear the status between two Playwright reads.
    // Observe each changed response and its terminal UI state in the same turn.
    async function rejectedDirectory(transform, message = "Invalid desktop directory") {
      alteredReplies.set("/v1/contacts", transform);
      await Promise.all([
        page.waitForResponse((response) =>
          response.url() === gateway + "/v1/contacts" &&
          response.ok() && response.request().method() === "POST"),
        page.locator("#reload-contacts").click(),
      ]);
      const snapshot = await page.waitForFunction(() => {
        const contacts = document.querySelector("#contacts");
        if (contacts.hasAttribute("aria-busy") || document.querySelector("#reload-contacts").disabled)
          return false;
        const status = document.querySelector("#recipient-status");
        return {
          message: status.innerText,
          visible: status.getClientRects().length > 0,
          contacts: contacts.querySelectorAll("button").length,
        };
      });
      try {
        assert.deepEqual(await snapshot.jsonValue(), { message, visible: true, contacts: originalRows.length });
        assert.deepEqual(await page.locator("#contacts button").allTextContents(), originalRows);
        assert.ok(await contact.isEnabled());
      } finally {
        await snapshot.dispose();
      }
    }
    const originalRows = await page.locator("#contacts button").allTextContents();
    assert.ok(originalRows.some((name) => name.includes("Recipient")));
    for (const [status, denied] of [[503, false], [429, false], [403, true], [503, true], [401, true], [0, false]]) {
      directoryStatus = status;
      await page.locator("#reload-contacts").click();
      await page.locator("#reload-contacts:enabled").waitFor();
      assert.deepEqual(await page.locator("#contacts button").allTextContents(), denied ? [] : originalRows);
      if (!denied) assert.ok(await contact.isEnabled());
    }
    const invalidSignature = "Recipient signature verification failed";
    await rejectedDirectory((reply) => ({
      ...reply, offices: [{url: "https://forged.invalid", key: "aa".repeat(32)}],
    }));
    await rejectedDirectory((reply) => ({...reply, records: []}));
    await rejectedDirectory((reply) => ({...reply, pageProof: undefined, records: []}));
    await rejectedDirectory((reply) => {
      reply.records[0].name += " forged";
      return reply;
    }, invalidSignature);
    assert.ok(await page.locator("#directory-warning").isVisible());
    await capture("forged-contact");
    await rejectedDirectory((reply) => {
      reply.records[0].avatarRevision = "999";
      reply.records[0].avatar = "data:image/png;base64,AA==";
      return reply;
    }, invalidSignature);
    // Removing the entire profile must not downgrade a signed directory row.
    await rejectedDirectory((reply) => {
      const row = reply.records[0];
      delete row.profileProof;
      delete row.online;
      delete row.avatarRevision;
      delete row.avatar;
      return reply;
    }, invalidSignature);
    await rejectedDirectory((reply) => ({
      ...reply, gateways: [["https://forged.local", "a".repeat(64), "b".repeat(64)]],
    }));
    alteredReplies.delete("/v1/contacts");
  });
  const recipientUrl = gateway + "/v1/recipient";
  // Directory refreshes also challenge this gateway. Corrupt the response
  // only while recipient selection has locked the list, even if it rerenders.
  await page.evaluate((url) => {
    const original = window.fetch;
    const contacts = document.querySelector("#contacts");
    window.fetch = async (input, init) => {
      if (String(input) !== url || !contacts.inert) return original(input, init);
      window.fetch = original;
      const response = await original(input, init);
      if (!response.ok) return response;
      return Response.json({
        ...(await response.json()),
        signature: "00".repeat(64),
      });
    };
  }, gateway + "/v1/challenge");
  await page.locator("#reload-contacts").click();
  await page.locator("#reload-contacts:enabled").waitFor();
  await contact.waitFor();
  assert.ok(await page.locator("#directory-warning").isHidden());
  let recipientRequests = 0;
  page.on("request", (request) => {
    if (request.url() === recipientUrl) recipientRequests++;
  });
  await contact.click();
  await page.getByText("Gateway identity changed", { exact: true }).waitFor();
  assert.equal(recipientRequests, 0);
  missingRecipient = true;
  await contact.click();
  await page
    .getByText("Device unavailable through this gateway", { exact: true })
    .waitFor();
  missingRecipient = false;
  alteredReplies.set("/v1/recipient", (result) => {
    result.x25519_pub[0] ^= 1;
    return result;
  });
  await contact.click();
  await page
    .getByText("Recipient signature verification failed", { exact: true })
    .waitFor();
  alteredReplies.delete("/v1/recipient");
  // Losing the gateway after a signed list was rendered still reaches
  // local history. Stop at that boundary so the next click can exercise
  // the ordinary live lookup on the same row.
  await contact.evaluate(async (button, url) => {
    const fetch = window.fetch;
    const request = navigator.locks.request;
    let lost = 0;
    try {
      window.fetch = (input, ...args) => {
        if (String(input) !== url) return fetch.call(window, input, ...args);
        lost++;
        return Promise.reject(new TypeError("Gateway unreachable"));
      };
      navigator.locks.request = function (name, ...args) {
        if (name === "mesh-talk-pwa/submission" && args[0]?.ifAvailable)
          return Promise.reject(Error("Reached verified history"));
        return request.call(this, name, ...args);
      };
      await button.onclick();
      if (lost !== 1 || document.querySelector("#recipient-status").textContent !== "Reached verified history")
        throw Error("Transport loss blocked verified contact history");
    } finally {
      window.fetch = fetch;
      navigator.locks.request = request;
    }
  }, recipientUrl);
  await page.locator("#reload-contacts:enabled").waitFor();
  let proof;
  // An automatic directory refresh can take the gate during Playwright's
  // actionability checks. Wait for the actual POST, not for its disabled
  // refresh button to become clickable before we let the response through.
  const directoryRequest = page.waitForRequest(
    (r) => r.url() === gateway + "/v1/contacts" && r.method() === "POST",
  );
  directoryGate = Promise.withResolvers();
  try {
    await Promise.all([
      directoryRequest,
      page.locator("#reload-contacts").evaluate((button) => button.click()),
    ]);
    assert.ok(await page.locator("#reload-contacts").isDisabled());
    // Start the proof deadline at selection and observe failures while the
    // gate is still owned here, before exercising unrelated chat controls.
    [proof] = await Promise.all([
      page.waitForRequest((r) => r.url() === recipientUrl && r.method() === "POST"),
      contact.click(),
    ]);
    await page.locator("#compose:visible").waitFor();
    assert.equal(await page.locator("#reload-contacts").getAttribute("aria-busy"), null);
  } finally {
    directoryGate.resolve();
    directoryGate = undefined;
  }
  assert.deepEqual(
    await page.evaluate(async () => {
      const { addressScope } = await import("./routes.js");
      return [
        "computer.local:8877",
        "192.168.0.3",
        "172.31.0.1",
        "[fd01::a]",
        "[fe80::3]",
        "127.0.0.1",
        "[::1]",
        "office.workers.dev",
        "8.8.8.8",
        "office.example",
        "100.64.0.1",
      ].map((h) => addressScope("https://" + h));
    }),
    [
      "lan",
      "lan",
      "lan",
      "lan",
      "lan",
      "local",
      "local",
      "public",
      "public",
      "unknown",
      "unknown",
    ],
  );
  assert.equal(await page.locator("main #forwarding, main #refresh, main #nodes").count(), 0);
  assert.ok(await welcome.isHidden());
  await page.locator("#settings").tap();
  await page.locator("#chat-info").waitFor();
  assert.ok(await page.locator("#connections").isHidden());
  assert.ok(await page.locator("#app-updates").isHidden());
  await capture("chat-details");
  await page.locator("#chat-connection").tap();
  const desktop = page.locator("#nodes li.current");
  await checkRuntime("MT-PWA-007", "browser_runtime", async () => {
    await desktop.getByText("Same-account PC · Loopback").waitFor();
    assert.equal(await desktop.getByRole("button").count(), 0);
    await desktop.locator('[data-state="reachable"]').waitFor();
    await desktop.getByText(/^Connected/).waitFor();
    assert.ok(desktopEvents > 0);
  });
  await capture("routes");
  await page.locator("#device-settings summary").click();
  await page.getByText(/Recipient · Account [a-f0-9]{32}/).waitFor();
  await capture("devices");
  await checkRuntime("MT-PWA-024", "browser_runtime", async () => {
    await page.goBack();
    await page.locator("#details").waitFor({ state: "hidden" });
    assert.equal(
      await page.evaluate(() => document.activeElement.id),
      "settings",
    );
    await page.locator("#compose:visible").waitFor();
  });
  await capture("empty");
  const { verifyPhoneRemarks } = await import("../validation/pwa-phone-pair.mjs");
  await verifyPhoneRemarks(page, capture);
  await checkRuntime("MT-PWA-016", "browser_runtime", async () => {
    await page.locator("#greet").click();
    assert.equal(await page.locator("#message-text").inputValue(), "Hi 👋");
    assert.equal(await page.locator("#reply-list li").count(), 0);
  });
  await page.locator("#message-text").fill("");
  const replay = await page.evaluate(
    async ({ url, body }) =>
      (
        await fetch(url, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body,
        })
      ).status,
    { url: recipientUrl, body: proof.postData() },
  );
  await checkRuntime("MT-PWA-015", "backend_runtime", async () => {
    assert.equal(replay, 403);
  });
  console.log(
    "Passed no-target linking, signed contacts, replay denial, empty and forged lists, restored tab and reload.",
  );
  const enrolled = enrollRequests;
  await page.goto("about:blank");
  await page.goto(
    qr.replace(encode(source.ed25519_pub), "0".repeat(64)) +
      "&to=" +
      recipientId,
  );
  await page
    .locator("#recipient-status")
    .getByText("Gateway identity changed")
    .waitFor();
  assert.equal(enrollRequests, enrolled);
  await scanWith("&to=" + recipientId);
  await page.locator("#pair").getByText("Open chat").waitFor();
  assert.equal(enrollRequests, enrolled);
  await page.locator("#pair button").click();
  await page.locator("#qr-feedback").getByText(/Pairing wasn’t accepted/).waitFor();
  assert.match(await page.locator("#qr-feedback").innerText(), /keep it open/);
  assert.ok(await page.locator("#scan").isVisible());
  const fresh = JSON.parse(await invite());
  await page.goto("about:blank");
  await page.goto(qr.replace(code, fresh.code) + "&to=" + recipientId);
  await page.locator("#pair button").click();
  await page.locator("#compose:visible").waitFor();
  assert.equal(enrollRequests, enrolled + 2);
  assert.ok(await welcome.isHidden());
  await page.locator("#return").click();
  assert.equal(
    await page.locator("#choose input:not([type=search])").count(),
    0,
  );
  console.log(
    "Passed paired phone contact QR, replay rejection and verified chat without device ID entry.",
  );
  await page.locator("#people-tab").click();
  await page.locator("#reload-contacts:enabled").waitFor();
  assert.ok(await hint.isHidden());
  await page.locator("#chats-tab").click();
  await page.locator("#recent").waitFor();
  await page.locator("#people-tab").click();
  await page.waitForFunction(() =>
    [...document.querySelectorAll("#nodes li")].some(row =>
      row.querySelector("strong")?.textContent.includes("Same-account PC") &&
      row.querySelector("small")?.textContent.startsWith("Connected")));
  await page.locator("#reload-contacts").click();
  await page.locator("#reload-contacts:enabled").waitFor();
  // A return to an unchanged live directory must not flash the loading
  // state. Inspect the first paint before a fast loopback reply can hide it.
  await page.locator("#chats-tab").click();
  const beforeSwitch = desktopEvents;
  for (let visit = 0; visit < 3; visit++) {
    await page.locator("#recent").click();
    await page.locator("#compose:visible").waitFor();
    await page.evaluate(async () => {
      const hint = document.querySelector("#contact-hint");
      const list = document.querySelector("#choose");
      const returned = new Promise((resolve, reject) => {
        const timeout = setTimeout(() => {
          observer.disconnect();
          reject(Error("Conversation did not return to the directory"));
        }, 10000);
        const observer = new MutationObserver(() => {
          if (list.hidden) return;
          clearTimeout(timeout);
          observer.disconnect();
          resolve();
        });
        observer.observe(list, { attributes: true, attributeFilter: ["hidden"] });
      });
      document.querySelector("#return").click();
      await returned;
      if (hint.dataset.cached !== "false" || hint.dataset.state !== "ready" ||
          document.querySelector("#reload-contacts").disabled)
        throw Error("Returning to the same verified desktop started another directory read");
    });
  }
  assert.equal(desktopEvents, beforeSwitch, "navigation must keep the desktop subscription");
  console.log("Passed warm returns without a directory read, loading flash or reconnect.");
  assert.ok(
    requests.length > 0 &&
      requests.every(
        (request) =>
          !request.url().includes(hash) && !request.postData()?.includes(hash),
      ),
  );
  await page.locator("#prefs-tab").click();
  await page.locator('[data-detail="device-settings"]').click();
  await linked.waitFor();
  await page.locator("#relink").click();
  await capture("relink");
  const beforeMismatch = enrollRequests;
  const mismatch =
    qr.replace(encode(source.ed25519_pub), "0".repeat(64)) +
    "&to=" +
    recipientId;
  await scanFrame(mismatch);
  await page
    .locator("#pair-status")
    .getByText("Gateway identity changed")
    .waitFor();
  assert.ok(await page.locator("#scan-host").isHidden());
  assert.equal(await page.evaluate(() => window.stoppedTracks()), 1);
  await page.locator("#manual summary").click();
  await page.locator("#pair-status:empty").waitFor({ state: "attached" });
  await checkRuntime("MT-PWA-023", "browser_runtime", async () => {
    await submit(mismatch);
    await page
      .locator("#pair-status")
      .getByText("Gateway identity changed")
      .waitFor();
    assert.equal(enrollRequests, beforeMismatch);
  });
  await submit(replacement);
  await page.getByText(/Pairing failed.*declined/).waitFor();
  await page.locator("#return").click();
  await page.locator("#compose:visible").waitFor();
  async function queue(text, tab = page) {
    await tab.locator("#message-text").fill(text);
    await tab.getByRole("button", { name: "Send", exact: true }).click();
    await tab.locator("#reply-list li.own").filter({ hasText: text }).waitFor();
    await tab.waitForFunction(
      () => !document.querySelector("#send").hasAttribute("aria-busy"),
    );
  }
  async function pending() {
    return page.evaluate(async () => {
      const { openDatabase } = await import("./device.js");
      const db = await openDatabase();
      try {
        return await new Promise((resolve, reject) => {
          const request = db
            .transaction("outbox")
            .objectStore("outbox")
            .getAll();
          request.onsuccess = () =>
            resolve(request.result.map((row) => row.eventId).sort());
          request.onerror = () => reject(request.error);
        });
      } finally {
        db.close();
      }
    });
  }
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  await context.setOffline(true);
  await queue("First signed message");
  await page.locator("#deliver:visible").waitFor();
  await capture("offline");
  const first = await pending();
  assert.equal(first.length, 1);
  // No navigation hints for the other devices. Scope, pause and deduplicate
  // by durable intent before any network request can be made.
  await page.evaluate(async () => {
    const { openDatabase, savedBinding } = await import("./device.js");
    const { pendingDestinations, localPreference } = await import("./outbox.js");
    const { result, storageKey, protect, committed } = await import("./message-storage.js");
    const binding = await savedBinding();
    const original = await localPreference("last-recipient");
    const db = await openDatabase();
    const markers = [];
    try {
      const [first] = await result(db.transaction("outbox").objectStore("outbox").getAll());
      const key = await storageKey(db);
      for (let i = 0; i < 8; i++) {
        const recipient = "fixture-" + (i === 7 ? 0 : i);
        const eventId = "recovery-" + i;
        const peer = { ...original, device: recipient };
        markers.push({
          eventId, recipient, account: i === 6 ? "other" : first.account,
          requiresRetry: i === 5, sequence: i, route: "desktop",
          draft: await protect(key, eventId, { peer, text: "offline" }),
        });
      }
      const tx = db.transaction("outbox", "readwrite");
      const done = committed(tx);
      for (const row of markers) tx.objectStore("outbox").add(row);
      await done;
      const work = await pendingDestinations(binding);
      const expected = new Set([original.device, ...markers.slice(0,5).map(row => row.recipient)]);
      if (work.length !== expected.size || !work.every(({peer}) => expected.delete(peer.device)))
        throw Error("Account queue dropped, duplicated or unpaused a destination");
    } finally {
      const tx = db.transaction("outbox", "readwrite");
      const done = committed(tx);
      for (const row of markers) tx.objectStore("outbox").delete(row.eventId);
      await done;
      db.close();
    }
  });
  // Exercise the real storage owner with a pending record outside the
  // rendered inbox. Stay offline and remove only this synthetic marker.
  await page.evaluate(async () => {
    const { openDatabase } = await import("./device.js");
    const { pendingWork, localPreference, deliverPending } =
      await import("./outbox.js");
    const peer = await localPreference("last-recipient");
    const db = await openDatabase();
    const eventId = "synthetic-hidden-entry";
    async function change(add, officeKey, expires, issuer = officeKey) {
      const tx = db.transaction("outbox", "readwrite");
      const done = new Promise((resolve, reject) => {
        tx.oncomplete = resolve;
        tx.onabort = () => reject(tx.error);
      });
      const store = tx.objectStore("outbox");
      if (add) {
        const load = store.getAll();
        load.onsuccess = () => {
          const { account, recipient } = load.result[0];
          store.put({
            account,
            recipient,
            eventId,
            route: "office",
            officeKey,
            custody:
              expires === undefined
                ? undefined
                : { office: issuer, receipt: { expires } },
            requiresRetry: true,
          });
        };
      } else store.delete(eventId);
      await done;
    }
    try {
      const office = { key: "selected-office" };
      await change(true);
      if ((await pendingWork(peer, office)) !== "route")
        throw Error("An unassigned row cannot borrow the selected office");
      await change(true, office.key, Date.now() + 60_000);
      if ((await pendingWork(peer, office)) !== "route")
        throw Error("Live custody must suppress a manual retry");
      await change(true, office.key, Date.now() + 60_000, "previous-office");
      if ((await pendingWork(peer, office)) !== "manual")
        throw Error("Prior custody must not hide a lost transfer response");
      if ((await pendingWork(peer, { key: "previous-office" })) !== "route")
        throw Error("Only the pinned destination can resolve a lost transfer");
      const paused = await deliverPending(office, peer).then(
        () => false,
        (error) => error.retryRequired === true,
      );
      if (!paused) throw Error("Transferred row must reach the retry guard");
      await change(true, office.key, Date.now());
      if ((await pendingWork(peer, office)) !== "manual")
        throw Error("Expired custody must release the original retry");
      await change(true, office.key);
      if (
        (await pendingWork(peer, office)) !== "manual" ||
        (await pendingWork(peer, { key: "other-office" })) !== "route" ||
        (await pendingWork(peer, null)) !== "ready" ||
        (await pendingWork({ ...peer, device: "other" }, {})) !== null
      )
        throw Error("Retry scope mismatch");
    } finally {
      await change(false);
      db.close();
    }
    if ((await pendingWork(peer, {})) !== "route")
      throw Error("Unexpected office submission");
  });
  await page.reload();
  await page.locator("#compose:visible").waitFor();
  const otherTab = await context.newPage();
  try {
    await otherTab.goto(origin + "/mesh-talk/pwa/");
    await otherTab.locator("#choose:visible").waitFor();
    await otherTab.locator("#recent").click();
    await otherTab.locator("#compose:visible").waitFor();
    await Promise.all([
      queue("Second signed message"),
      queue("Message queued in another tab", otherTab),
    ]);
  } finally {
    await otherTab.close();
  }
  const second = await pending();
  assert.equal(second.length, 3);
  assert.ok(second.includes(first[0]));
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  await context.setOffline(true);
  await page.reload();
  await page.locator("#deliver:visible").waitFor();
  assert.deepEqual(await pending(), second);
  assert.equal(
    await page.locator("#forwarding").getAttribute("data-state"),
    "offline",
  );
  submitStatus = 502;
  await context.setOffline(false);
  await page.locator("#send-status").filter({hasText: /Message saved/}).waitFor();
  assert.match(await page.locator("#connection-issue").textContent(), /could not forward the message.*502/);
  assert.deepEqual(await pending(), second);
  for (const [code, message] of [
    [503, /computer is busy.*503/],
    [504, /timed out waiting.*504/],
    [403, /contact permissions.*403/],
  ]) {
    submitStatus = code;
    // A temporarily unavailable gateway should recover without another tap.
    if (code !== 503) await page.locator("#deliver").click();
    await page.waitForFunction((code) => document.querySelector("#connection-issue").textContent.includes(String(code)), code);
    assert.match(await page.locator("#connection-issue").textContent(), message);
    assert.doesNotMatch(await page.locator("#send-status").textContent(), /50\d|403|post office/i);
    assert.equal(
      await page.locator("#forwarding").getAttribute("data-state"),
      code === 403 ? "denied" : "error",
    );
    assert.deepEqual(await pending(), second);
  }
  async function assertManualRetry() {
    await page.reload();
    await page.getByText(/Sending paused/).waitFor();
    await page.locator("#return").click();
    await page.locator("#recent").click();
    await page.getByText(/Sending paused/).waitFor();
    assert.deepEqual(await pending(), second);
    await page.waitForFunction(
      () => !document.querySelector("#send").hasAttribute("aria-busy"),
    );
    assert.ok(
      await page.evaluate(() => {
        window.dispatchEvent(new Event("online"));
        document.dispatchEvent(new Event("visibilitychange"));
        return (
          !document.querySelector("#deliver").hidden &&
          !document.querySelector("#send").hasAttribute("aria-busy")
        );
      }),
      "a rejected proof or authorization must not be retried on resume",
    );
  }
  await assertManualRetry();
  submitStatus = 0;
  alteredReplies.set("/v1/account-chat", () => "00".repeat(64));
  await page.locator("#deliver").click();
  await page.locator("#send-status").filter({hasText: "Couldn’t verify the response"}).waitFor();
  assert.equal(await page.locator("#connection-issue").textContent(), "Invalid desktop response");
  assert.deepEqual(await pending(), second);
  await assertManualRetry();
  alteredReplies.delete("/v1/account-chat");
  await page.locator("#deliver").click();
  await page.waitForFunction(
    () =>
      document.querySelectorAll("li.own small").length === 3 &&
      [...document.querySelectorAll("li.own small")].every((el) =>
        el.textContent.endsWith("Delivered"),
      ),
  );
  assert.equal(browserExchanges, 0);
  assert.deepEqual(await pending(), []);
  assert.equal(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= window.innerWidth,
    ),
    true,
  );
  const account = await page.evaluate(async () => {
    const { savedBinding } = await import("./device.js");
    const { fingerprint } = await import("./wire.js");
    const binding = await savedBinding();
    return fingerprint(
      "mesh-talk-account-v1",
      Uint8Array.from(binding.certificate.account_ed25519_pub),
    );
  });
  // Hold automatic checks during one peer append so the base cannot
  // be displaced by an intervening read from the same device.
  await page.locator("#settings").click();
  await page.locator("#refresh").waitFor({ state: "visible" });
  await page.waitForFunction(
    () => !document.getElementById("refresh").disabled,
  );
  const prior = await page.evaluate(async () => {
    const { localPreference } = await import("./outbox.js");
    const { accountChat } = await import("./recipient.js");
    return accountChat(await localPreference("last-recipient"));
  });
  peer.stdin.write("/account-msg " + account + " Native reply for phone\n");
  await readMatch(
    peerLines,
    /(account message sent|account send failed:.*)/,
  ).then((line) => assert.equal(line, "account message sent"));
  // The sender reports local acceptance even when delivery is still pending.
  // Corrupt a pull only after the gateway has observed this specific reply.
  await nextMatch(/from .*: (Native reply for phone)$/);
  const lengths = [];
  alteredReplies.set("/v1/account-chat", (wire) => {
    lengths.push(wire.length);
    return wire;
  });
  try {
    const identical = await page.evaluate(async (base) => {
      const { localPreference } = await import("./outbox.js");
      const { accountChat } = await import("./recipient.js");
      const peer = await localPreference("last-recipient");
      const delta = await accountChat(
        peer,
        undefined,
        undefined,
        undefined,
        base.historyVersion,
        base.messages,
      );
      const full = await accountChat(peer);
      return (
        delta.messages.some((m) => m.text === "Native reply for phone") &&
        JSON.stringify(delta.messages) === JSON.stringify(full.messages)
      );
    }, prior);
    assert.equal(identical, true);
    assert.equal(lengths.length, 2);
    assert.ok(
      lengths[0] < lengths[1],
      "one new reply must not repeat the prior window",
    );
    console.log(
      "History append encrypted bytes, incremental / full",
      lengths.map((n) => n / 2),
    );
  } finally {
    alteredReplies.delete("/v1/account-chat");
  }
  await page.locator("#close").click();
  alteredReplies.set("/v1/account-chat", (wire) => {
    assert.ok(wire.length > 128);
    return wire.slice(0, -2) + (wire.endsWith("00") ? "ff" : "00");
  });
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await page.locator("#send-status").filter({hasText: "Couldn’t verify the response"}).waitFor();
  assert.equal(await page.locator("#connection-issue").textContent(), "Invalid desktop response");
  alteredReplies.delete("/v1/account-chat");
  await page.waitForFunction(
    () => !document.getElementById("refresh").disabled,
  );
  // Measure the visible chat's next paint independently of network latency.
  // Headless tabs need a simulated lifecycle transition.
  const resumeMs = await page.evaluate(async () => {
    Object.defineProperty(document, "hidden", {
      configurable: true,
      value: true,
    });
    try {
      document.dispatchEvent(new Event("visibilitychange"));
    } finally {
      delete document.hidden;
    }
    if (document.hidden) throw Error("Chat must be in the foreground");
    const start = performance.now();
    document.dispatchEvent(new Event("visibilitychange"));
    await new Promise((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(resolve)),
    );
    if (!document.getElementById("message-text").getClientRects().length)
      throw Error("Composer missing on resume");
    return performance.now() - start;
  });
  console.log("Simulated foreground chat paint (ms)", resumeMs);
  assert.ok(resumeMs < 300);
  await page.getByText("Native reply for phone", { exact: true }).waitFor();
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await page.waitForFunction(
    () => !document.getElementById("refresh").disabled,
  );
  assert.equal(
    await page.getByText("Native reply for phone", { exact: true }).count(),
    1,
  );

  // Repeated opens within the fresh interval must keep the original deadline.
  // The foreground check sets disabled synchronously before starting network I/O.
  const burst = await page.evaluate(() => {
    const recent = document.getElementById("recent");
    const refresh = document.getElementById("refresh");
    const start = performance.now();
    for (let i = 0; i < 100; i++) {
      recent.click();
      if (refresh.disabled) return { extra: true };
    }
    return { extra: false, elapsed: performance.now() - start };
  });
  assert.equal(burst.extra, false);
  assert.ok(burst.elapsed < 5000);
  // Exercise the sealed gateway reply, not just the rendered list (which
  // would also deduplicate a redundant full response).
  const conditionalRead = () =>
    page.evaluate(async () => {
      const { localPreference } = await import("./outbox.js");
      const { accountChat } = await import("./recipient.js");
      const contact = await localPreference("last-recipient");
      const full = await accountChat(contact);
      const repeat = await accountChat(
        contact,
        undefined,
        undefined,
        undefined,
        full.historyVersion,
      );
      const miss = await accountChat(
        contact,
        undefined,
        undefined,
        undefined,
        "0".repeat(64),
      );
      return {
        full: full.messages.length,
        same: repeat.unchanged,
        repeated: repeat.messages.length,
        restored: miss.messages.length,
      };
    });
  const conditional = await conditionalRead();
  assert.ok(conditional.full > 0);
  assert.equal(conditional.same, true);
  assert.equal(conditional.repeated, 0);
  assert.equal(conditional.restored, conditional.full);
  await page.reload();
  await page.locator("#compose:visible").waitFor();
  await page.getByText("Native reply for phone", { exact: true }).waitFor();
  await queue("Reply after receiving a native message");
  await page
    .locator("li.own")
    .filter({ hasText: "Reply after receiving" })
    .getByText(/Delivered$/)
    .waitFor();
  await page.setViewportSize({ width: 320, height: 380 });
  await page.waitForFunction(() => {
    const el = document.querySelector("#history");
    return (
      el.clientHeight > 0 &&
      el.scrollHeight - el.clientHeight > 65 &&
      document.querySelector("main").clientHeight <= 380
    );
  });
  // A failed foreground check adds a line above the editor. At the
  // bottom, keep the last receipt in view. Identical checks stay silent.
  const checkReplies = async () => {
    await page.locator("#settings").click();
    await page.locator("#refresh").click();
    await page.waitForFunction(() => !document.querySelector("#refresh").disabled && history.state?.view === "chat");
  };
  const gap = () => page.locator("#history").evaluate((el) =>
    el.scrollHeight - el.clientHeight - el.scrollTop);
  await page.locator("#history").evaluate((el) => (el.scrollTop = el.scrollHeight));
  challengeStatus = 503;
  try {
    await checkReplies();
    await page.locator("#send-status").filter({ hasText: /Couldn’t check new messages/ }).waitFor();
    assert.match(await page.locator("#connection-issue").textContent(), /503/);
    assert.ok(Math.abs(await gap()) <= 1, "Connection notice obscured the latest receipt");
    await page.evaluate(() => {
      window.chatMutations = 0;
      window.chatObserver = new MutationObserver((records) => window.chatMutations += records.length);
      for (const el of document.querySelectorAll("#reply-list, #send-status, #forwarding, #subtitle"))
        window.chatObserver.observe(el, { childList:true, characterData:true, subtree:true });
    });
    await checkReplies();
    assert.equal(await page.evaluate(() => {
      window.chatObserver.disconnect();
      return window.chatMutations;
    }), 0, "Unchanged checks rewrote visible chat content");
    await page.locator("#history").evaluate((el) => (el.scrollTop = 0));
  } finally {
    challengeStatus = 0;
  }
  await checkReplies();
  assert.equal(await page.locator("#send-status").textContent(), "");
  assert.ok(await page.locator("#history").evaluate((el) => el.scrollTop < 5));
  console.log("Passed stable chat checks, pinned receipts and scrolled recovery.");
  await page.locator("#history").evaluate((el) => (el.scrollTop = 0));
  await page.locator("#latest").waitFor();
  await page.locator("#reply-list button").first().focus();
  peer.stdin.write("/account-msg " + account + " Got it, see you soon!\n");
  assert.equal(
    await readMatch(peerLines, /(account message sent|account send failed:.*)/),
    "account message sent",
  );
  // No refresh tap or visibility change. The foreground conversation receives it.
  await page
    .getByText("Got it, see you soon!", { exact: true })
    .waitFor({ timeout: 20000 });
  await page
    .locator("#latest.unread")
    .getByText("1 new", { exact: true })
    .waitFor();
  assert.ok(await page.locator("#history").evaluate((el) => el.scrollTop < 5));
  assert.ok(
    await page
      .locator("#reply-list button")
      .first()
      .evaluate((el) => document.activeElement === el),
  );
  const jumpFits = await page.locator("#latest").evaluate((button) => {
    const jump = button.getBoundingClientRect();
    const history = document.querySelector("#history").getBoundingClientRect();
    const compose = document.querySelector("#compose").getBoundingClientRect();
    return (
      history.height >= 44 &&
      history.bottom <= jump.top &&
      jump.bottom <= compose.top &&
      compose.bottom <= innerHeight + 1
    );
  });
  assert.ok(jumpFits, "Unread control must not cover messages or composer");
  await capture("unread");
  await page.locator("#latest").click();
  await page.locator("#latest").waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 390, height: 844 });
  assert.equal(observed.size, 3);
  for (const count of observed.values()) assert.equal(count, 1);
  console.log(
    "Passed ordinary account DM, retry without duplicates and foreground reply.",
  );
  await capture("chat");
  await page.setViewportSize({ width: 320, height: 510 });
  // The visual viewport owner applies the smaller height on the next frame.
  // Capture the user's position at the same size as the search interaction.
  const waitForChatViewport = () => page.waitForFunction(() => {
    const chat = document.querySelector("main[data-view=chat]");
    return chat && Math.abs(chat.clientHeight - visualViewport.height) < 2;
  });
  await waitForChatViewport();
  await checkRuntime("MT-PWA-003", "browser_runtime", async () => {
    await page.locator("#history").evaluate((el) => { el.scrollTop = 0; });
    const readingOffset = () => page.evaluate(() => {
      const pane = document.querySelector("#history").getBoundingClientRect();
      const first = document.querySelector("#reply-list [data-message]");
      return Math.round(first.getBoundingClientRect().top - pane.top);
    });
    const original = await readingOffset();
    await page.locator("#find").click();
    await page.locator("#query").fill("signed message");
    await page.getByText("2 / 2", { exact: true }).waitFor();
    await page.locator("#older").click();
    assert.equal(
      await page.locator(".match button").textContent(),
      "First signed message",
    );
    assert.ok(await page.locator("#latest").isHidden());
    assert.equal(await page.locator(".match mark").textContent(), "signed message");
    await capture("find");
    await page.locator("#newer").click();
    assert.equal(
      await page.locator(".match button").textContent(),
      "Second signed message",
    );
    await page.locator("#query").fill("no such message");
    await page.locator("#matches").getByText("None").waitFor();
    // Model a late insertion above the original reading row. A saved pixel
    // offset alone would move that row down by the height of the insertion.
    await page.locator("#reply-list").evaluate((list) => {
      const earlier = document.createElement("li");
      earlier.id = "late-fixture";
      earlier.style.height = "60px";
      earlier.style.flexShrink = "0";
      list.prepend(earlier);
    });
    await page.locator("#end-find").click();
    assert.ok(Math.abs(await readingOffset() - original) <= 1);
    await page.locator("#late-fixture").evaluate((node) => node.remove());
    await page.locator("#find").click();
  });
  await page.locator("#query").fill("[.*]");
  assert.equal(await page.locator("#reply-list mark").count(), 0);
  await page.locator("#end-find").click();
  await page.locator("#history").evaluate((el) => (el.scrollTop = 0));
  await page.locator("#latest").waitFor();
  for (const [width, height] of [[667, 375], [320, 510]]) {
    await page.setViewportSize({ width, height });
    await waitForChatViewport();
    assert.ok(await page.evaluate(() => {
      const bar = document.querySelector("main header");
      const log = document.querySelector("#history");
      const message = log.querySelector("[data-message] button");
      log.scrollTop += message.getBoundingClientRect().top - log.getBoundingClientRect().top - 5;
      const rect = message.getBoundingClientRect();
      return bar.getBoundingClientRect().bottom <= log.getBoundingClientRect().top &&
        message.contains(document.elementFromPoint(rect.left + 12, rect.top + 12));
    }), "The first scrolled message must be below the header and receive taps");
  }
  await page.locator("#history").evaluate((el) => (el.scrollTop = 0));
  await capture("latest");
  await page.evaluate(async () => {
    const { localPreference } = await import("./outbox.js");
    const { hex } = await import("./wire.js");
    const { savedBinding } = await import("./device.js");
    const name =
      "recents/" + hex((await savedBinding()).certificate.account_ed25519_pub);
    const first = document.querySelector("#reply-list [data-message]");
    const top = document.querySelector("#history").getBoundingClientRect().top;
    const expected = Math.round(first.getBoundingClientRect().top - top);
    for (let i = 0; i < 80; i++) {
      const projection = (await localPreference(name))?.at(-1)?.[1];
      if (
        projection?.anchor?.id === first.dataset.message &&
        Math.abs(projection.anchor.offset - expected) <= 1 &&
        !projection.unread.length
      )
        return;
      await new Promise((resolve) => setTimeout(resolve, 50));
    }
    const el = document.querySelector("#history");
    throw Error(
      "Position not persisted " +
        JSON.stringify({
          top: el.scrollTop,
          h: el.scrollHeight,
          c: el.clientHeight,
          ids: el.querySelectorAll("[data-message]").length,
          entries: (await localPreference(name))?.length,
        }),
    );
  });
  await checkRuntime("MT-PWA-006", "browser_runtime", async () => {
    await page.reload();
    await page.locator("#latest").waitFor({ timeout: 5000 });
    assert.ok(await page.locator("#history").evaluate((el) => el.scrollTop < 5));
  });
  console.log("Passed reading position recovery after reload.");
  await page.locator("#latest").click();
  await page.locator("#latest").waitFor({ state: "hidden" });
  await page.setViewportSize({ width: 390, height: 844 });
  // WebKit can publish the history before finishing edit restoration.
  await page.waitForFunction(() =>
    innerWidth === 390 && !document.querySelector("#message-text").disabled &&
    !document.querySelector("dialog[open]"),
  );
  const incomingBubble = page
    .locator("#reply-list button")
    .filter({ hasText: "Got it, see you soon!" });
  // Exercise the gesture state machine in both engines without OS touch synthesis.
  const swipe = (dy, cancel = false, reverse = false, hold = false) =>
    incomingBubble.evaluate(
      (node, { dy, cancel, reverse, hold }) => {
        function emit(type, x, y) {
          const event = new Event(type, { bubbles: true, cancelable: true });
          const points = [{ clientX: x, clientY: y }];
          Object.assign(event, {
            touches: type === "touchend" ? [] : points,
            changedTouches: points,
          });
          node.dispatchEvent(event);
        }
        emit("touchstart", 140, 100);
        emit("touchmove", reverse ? 24 : 60, 100 + dy);
        if (cancel) emit("touchcancel", 60, 100);
        if (hold) {
          window.finishQuoteSwipe = () => {
            delete window.finishQuoteSwipe;
            emit("touchend", 60, 100 + dy);
            return node.isConnected;
          };
          return;
        }
        emit("touchend", 60, 100 + dy);
      },
      { dy, cancel, reverse, hold },
    );
  await checkRuntime("MT-PWA-032", "browser_runtime", async () => {
    await swipe(42);
    assert.ok(await page.locator("#quote").isHidden());
    await swipe(0, false, true);
    assert.ok(await page.locator("#quote").isHidden());
    await swipe(0, true);
    assert.ok(await page.locator("#quote").isHidden());
    await page.emulateMedia({ reducedMotion: "reduce" });
    await swipe(0, false, false, true);
    assert.ok(await incomingBubble.evaluate((node) => {
      const style = getComputedStyle(node);
      return node.classList.contains("quote-ready") &&
        style.outlineStyle !== "none" && parseFloat(style.outlineWidth) >= 2 &&
        style.translate === "none";
    }), "A stationary quote gesture still needs a visible cue");
    await incomingBubble.evaluate((node) => {
      node.dispatchEvent(new Event("touchcancel", { bubbles: true }));
      delete window.finishQuoteSwipe;
    });
    await page.emulateMedia({ reducedMotion: "no-preference" });
    // An unchanged inbox read can finish between touchmove and touchend.
    // End the gesture on the original button, as a real touch would.
    await page.locator("#refresh:enabled").waitFor({ state: "attached" });
    await swipe(0, false, false, true);
    await checkReplies();
    assert.ok(
      await page.evaluate(() => window.finishQuoteSwipe()),
      "An unchanged refresh detached the active swipe target",
    );
    await page
      .locator("#excerpt")
      .getByText("Got it, see you soon!", { exact: true })
      .waitFor();
    assert.ok(await page.locator("#message-actions").isHidden());
    assert.ok(
      await page
        .locator("#message-text")
        .evaluate((node) => node === document.activeElement),
    );
  });
  await page.locator("#discard").click();
  // A tap leaves reading unobstructed. The single shortcut and long press
  // both lead to the same keyboard-accessible actions.
  await incomingBubble.tap();
  assert.ok(await page.locator("#message-actions").isHidden());
  assert.notEqual(
    await page.locator("#bubble-more svg").evaluate((icon) => getComputedStyle(icon).stroke),
    "none",
  );
  await page.locator("#bubble-more").tap();
  await capture("actions");
  assert.ok(await page.locator("#copy-message").evaluate((button) =>
    getComputedStyle(button).outlineStyle === "none"
  ), "Touch must not leave a keyboard ring on the default action");
  // A drag outside the sheet is not a dismiss tap, even after returning.
  await page.mouse.move(3, 64);
  await page.mouse.down();
  await page.mouse.move(3, 160, { steps: 4 });
  await page.mouse.move(3, 64, { steps: 4 });
  await page.mouse.up();
  assert.ok(await page.locator("#message-actions").isVisible());
  await page.mouse.click(3, 64);
  await page.waitForFunction(() => !history.state?.sheet);
  await incomingBubble.press("Enter");
  for (const id of ["copy-message", "quote-message", "select-text"]) {
    const action = page.locator("#" + id);
    await action.focus();
    assert.ok(await action.evaluate((node) => {
      const style = getComputedStyle(node);
      return node === document.activeElement && style.outlineStyle === "solid" &&
        parseFloat(style.outlineWidth) === 2;
    }), "Keyboard focus must remain visible on " + id);
  }
  const sheetHandle = page.locator("#actions-title");
  for (const distance of [30, 88]) {
    await page.locator("#message-actions").evaluate(async (sheet) => {
      await Promise.all(sheet.getAnimations().map((animation) => animation.finished));
    });
    const box = await sheetHandle.boundingBox();
    assert.ok(box);
    await page.mouse.move(box.x + 28, box.y + 6);
    await page.mouse.down();
    await page.mouse.move(box.x + 28, box.y + 6 + distance, { steps: 4 });
    await page.mouse.up();
    assert.equal(await sheetHandle.isVisible(), distance === 30);
  }
  await page.waitForFunction(() => !history.state?.sheet);
  assert.ok(await incomingBubble.evaluate((el) => el === document.activeElement));
  await incomingBubble.press("Enter");
  await page.goBack();
  await page.locator("#message-actions").waitFor({ state: "hidden" });
  await page.waitForFunction(
    () => document.activeElement?.closest("#reply-list button")?.textContent === "Got it, see you soon!",
  );
  assert.ok(await incomingBubble.evaluate((el) => el === document.activeElement));
  assert.ok(await page.locator("#chat").isVisible());
  await incomingBubble.click();
  // Reopening the same message must not give an old clipboard request focus.
  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: () => new Promise((_, reject) => {
          window.rejectPreviousCopy = () => reject(Error("denied"));
        }),
      },
    });
  });
  await page.locator("#copy-message").click();
  await page.locator("#cancel-action").click();
  await page.waitForFunction(() => !history.state?.sheet);
  await incomingBubble.click();
  await page.locator("#copy-message").focus();
  await page.evaluate(() => window.rejectPreviousCopy());
  assert.equal(await page.locator("#copy-result").textContent(), "");
  assert.ok(await page.locator("#copy-message").evaluate((el) => el === document.activeElement));
  await page.evaluate(() =>
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async () => {
          throw Error("denied");
        },
      },
    }),
  );
  await checkRuntime("MT-PWA-004", "browser_runtime", async () => {
    await page.locator("#copy-message").click();
    await page.getByText("Select Copy from the system menu.").waitFor();
    await capture("copy-fallback");
    assert.equal(
      await page
        .locator("#selection")
        .evaluate((el) => el.value.slice(el.selectionStart, el.selectionEnd)),
      "Got it, see you soon!",
    );
    await page.evaluate(() => {
      navigator.clipboard.writeText = async (text) => {
        window.copiedMessage = text;
      };
    });
    await page.locator("#copy-message").click();
    await page.getByText("Copied", { exact: true }).waitFor();
    assert.equal(
      await page.evaluate(() => window.copiedMessage),
      "Got it, see you soon!",
    );
    await page.waitForFunction(() => !history.state?.sheet);
    assert.ok(await page.locator("#message-actions").isHidden());
    // Stay still on the bubble until the shortcut is no longer needed.
    const holdMessage = (type) => incomingBubble.evaluate((node, kind) => {
      const event = new Event(kind, { bubbles: true, cancelable: true });
      const point = { clientX: 140, clientY: 100 };
      Object.assign(event, {
        changedTouches: [point],
        touches: kind === "touchstart" ? [point] : [],
      });
      node.dispatchEvent(event);
    }, type);
    await holdMessage("touchstart");
    await page.locator("#message-actions").waitFor();
    await holdMessage("touchend");
    assert.ok(await page.locator("#selection").isHidden());
    assert.ok(await page.locator("#bubble-more").isHidden());
    // Keep the same sheet and source while the history changes width,
    // then reduce its height as a software keyboard would.
    for (const [width, height] of [[820, 1148], [1180, 788], [1180, 370], [390, 844]]) {
      await page.setViewportSize({width, height});
      await page.waitForFunction(([w,h]) =>
        innerWidth === w && parseInt(document.querySelector("main").style.height) === h,
        [width, height]);
      assert.ok(await incomingBubble.evaluate(async node => {
        await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
        const bubble = node.getBoundingClientRect();
        const menu = document.querySelector("#message-actions").getBoundingClientRect();
        const fits = Math.max(bubble.top, innerHeight - bubble.bottom) >= menu.height + 18;
        return menu.width > 0 && menu.left >= 0 && menu.right <= innerWidth &&
          menu.top >= 0 && menu.bottom <= innerHeight &&
          (!fits || menu.bottom <= bubble.top || menu.top >= bubble.bottom);
      }), "Message actions lost the bubble after resize to " + width + "x" + height);
    }
    if (!useWebKit) {
      // Pinch changes visualViewport while 100vw stays at layout width.
      const originalWidth = await page.locator("#message-actions").evaluate((el) => el.offsetWidth);
      const cdp = await page.context().newCDPSession(page);
      try {
        await cdp.send("Emulation.setPageScaleFactor", { pageScaleFactor: 2 });
        await page.waitForFunction(() => {
          const view = visualViewport;
          const menu = document.querySelector("#message-actions");
          const rect = menu.getBoundingClientRect();
          return view.scale >= 1.9 && rect.left >= view.offsetLeft &&
            rect.right <= view.offsetLeft + view.width &&
            rect.bottom <= view.offsetTop + view.height &&
            menu.scrollWidth <= menu.clientWidth;
        });
      } finally {
        await cdp.send("Emulation.setPageScaleFactor", { pageScaleFactor: 1 });
        await cdp.detach();
      }
      await page.waitForFunction((width) => visualViewport.scale === 1 &&
        document.querySelector("#message-actions").offsetWidth === width, originalWidth);
    }
    await page.locator("#select-text").click();
    const selectPart = () => page.locator("#selection").evaluate((field) => {
      field.focus();
      field.setSelectionRange(4, 6);
    });
    await selectPart();
    await page.getByText("Copy selection", { exact: true }).waitFor();
    // Losing the range must never turn a partial copy into a full copy.
    await page.evaluate(() => {
      const field = document.querySelector("#selection");
      field.setSelectionRange(5, 5);
      window.copiedMessage = null;
      document.querySelector("#copy-message").click();
    });
    await page.waitForFunction(() => document.querySelector("#copy-message").disabled);
    assert.equal(await page.evaluate(() => window.copiedMessage), null);
    await page.locator("#select-all").click();
    assert.deepEqual(await page.locator("#selection").evaluate((field) => [
      field.selectionStart, field.selectionEnd === field.value.length,
    ]), [0, true]);
    await selectPart();
    await page.evaluate(async () => {
      const copy = navigator.clipboard.writeText;
      let finish;
      navigator.clipboard.writeText = () => new Promise((resolve) => { finish = resolve; });
      document.querySelector("#copy-message").click();
      document.querySelector("#selection").setSelectionRange(0, 3);
      finish();
      await Promise.resolve();
      navigator.clipboard.writeText = copy;
    });
    assert.deepEqual(await page.locator("#selection").evaluate((field) => [
      document.querySelector("#message-actions").open, field.selectionStart, field.selectionEnd,
    ]), [true, 0, 3]);
    await selectPart();
    await page.locator("#copy-message").click();
    await page.waitForFunction(() => !history.state?.sheet);
    assert.equal(await page.evaluate(() => window.copiedMessage), "it");
    await incomingBubble.click();
    await page.locator("#select-text").click();
    await selectPart();
    await page.evaluate(() => {
      navigator.clipboard.writeText = async (value) => {
        window.copiedMessage = value;
        throw Error("denied");
      };
    });
    await page.locator("#copy-message").click();
    await page.getByText("Select Copy from the system menu.").waitFor();
    assert.deepEqual(await page.locator("#selection").evaluate((field) => [
      window.copiedMessage, field.selectionStart, field.selectionEnd,
    ]), ["it", 4, 6]);
    await page.evaluate(() => Reflect.deleteProperty(navigator, "clipboard"));
  });
  await page.locator("#quote-message").click();
  await page.locator("#excerpt").waitFor();
  await capture("quote");
  await page.locator("#message-text").fill("First line\nSecond line");
  await capture("compose");
  await page.locator("#message-text:not([data-saving])").waitFor();
  await page.reload();
  await page.locator("#excerpt").waitFor();
  assert.equal(
    await page.locator("#excerpt").textContent(),
    "Got it, see you soon!",
  );
  assert.equal(
    await page.locator("#message-text").inputValue(),
    "First line\nSecond line",
  );
  console.log("Passed encrypted quote and text restart.");
  const oversized = "字".repeat(2730);
  await checkRuntime("MT-PWA-005", "browser_runtime", async () => {
    await page.locator("#message-text").fill(oversized);
    await page.locator("#send").click();
    await page.getByText("Shorten your message or remove the quote.").waitFor();
    assert.equal(await page.locator("#message-text").inputValue(), oversized);
    assert.equal(
      await page.locator("#excerpt").textContent(),
      "Got it, see you soon!",
    );
  });
  await capture("oversize");
  await page.locator("#message-text").fill("");
  await page.locator("#discard").click();
  assert.ok(await page.locator("#quote").isHidden());
  assert.equal(
    await page.getByText("Shorten your message or remove the quote.").count(),
    0,
  );
  // Wait for the quote deletion to commit before a second window restores it.
  await page.locator("#message-text:not([data-saving])").waitFor();
  const translated = await context.newPage();
  try {
    await translated.addInitScript(() =>
      Object.defineProperty(navigator, "languages", { value: ["zh-TW", "en"] }),
    );
    await translated.emulateMedia({ colorScheme: "dark" });
    await translated.setViewportSize({ width: 320, height: 568 });
    await translated.goto(qr);
    await translated.locator("#recent").click();
    await translated
      .getByRole("button", { name: "发送", exact: true })
      .waitFor();
    // The inert inbox behind the conversation may show the same preview.
    await translated.locator("#reply-list")
      .getByText("Got it, see you soon!", { exact: true })
      .waitFor();
    await checkRuntime("MT-PWA-008", "browser_runtime", async () => {
      assert.equal(await translated.locator("#pair").isVisible(), false);
      assert.ok(
        await translated
          .locator("#title")
          .evaluate((el) => el.scrollWidth <= el.clientWidth),
      );
      // A shifted composer can report the correct rectangle while its
      // ancestor clips the actual touch target below the visible history.
      await translated.evaluate(async () => {
        const root = document.documentElement;
        const view = visualViewport;
        const installed = root.hasAttribute("data-standalone");
        const resize = async () => {
          view.dispatchEvent(new Event("resize"));
          await new Promise(requestAnimationFrame);
        };
        root.dataset.standalone = "";
        try {
          Object.defineProperties(view, {
            offsetTop: { configurable: true, value: 64 },
            height: { configurable: true, value: 340 },
          });
          await resize();
          const main = document.querySelector("main").getBoundingClientRect();
          if (main.top !== 64 || main.bottom !== 404)
            throw Error("The chat must follow the panned visual viewport");
          for (const id of ["return", "message-text", "send"]) {
            const control = document.getElementById(id);
            const box = control.getBoundingClientRect();
            const hit = document.elementFromPoint(
              box.left + box.width / 2, box.top + box.height / 2,
            );
            if (!control.contains(hit))
              throw Error("Keyboard panning clipped " + id);
          }
        } finally {
          delete view.offsetTop;
          delete view.height;
          if (!installed) delete root.dataset.standalone;
          await resize();
        }
      });
    });
    await capturePhone(translated, "chat-zh");
    await checkRuntime("MT-PWA-029", "browser_runtime", async () => {
      await translated.locator("#chat").evaluate((node) =>
        Promise.all(node.getAnimations().map((animation) => animation.finished)));
      await translated.evaluate(() => {
        document.documentElement.dataset.standalone = "";
        const node = document.querySelector("#history");
        const drag = (type, x, time) => {
          const event = new Event(type, { bubbles: true });
          const point = { clientX: x, clientY: 269 };
          Object.defineProperty(event, "timeStamp", { value: time });
          Object.assign(event, {
            touches: type === "touchend" ? [] : [point],
            changedTouches: [point],
          });
          node.dispatchEvent(event);
        };
        drag("touchstart", 22, 0);
        drag("touchmove", 182, 500);
        const choose = document.querySelector("#choose");
        const chat = document.querySelector("#chat");
        const header = document.querySelector("main header");
        if (choose.hidden || !choose.inert || choose.getBoundingClientRect().width === 0 ||
            chat.getBoundingClientRect().x !== 160 || header.getBoundingClientRect().x !== 160)
          throw Error("An edge drag must reveal the inert list and move the whole chat");
        drag("touchend", 182, 1140);
      });
      await translated.locator("#chats-tab").waitFor();
      await translated.waitForFunction(() => !document.querySelector("#choose").inert);
      await translated.locator("#recent").click();
      await translated.locator("#message-text:enabled").waitFor();
      await translated.emulateMedia({
        colorScheme: "dark",
        reducedMotion: "reduce",
      });
      await translated.locator("#find").click();
      await translated.locator("#query").fill("Got it");
      await translated.goBack();
      await translated.locator("#lookup").waitFor({ state: "hidden" });
      await openChatConnections(translated);
      await translated.locator("#office-settings summary").first().click();
      await translated.locator("#route-status").waitFor();
      await capturePhone(translated, "settings-zh");
      assert.equal(
        await translated
          .locator("#details")
          .evaluate((d) => d.getAnimations().length),
        0,
      );
    });
    await translated.locator("#close").click();
    await translated.waitForFunction(() => history.state?.view === "chat");
    await translated.evaluate(() => {
      document.documentElement.dataset.standalone = "";
      const swipe = (node, dy, reverse = false, retreat = []) => {
        for (const [type, x, y] of [
          ["touchstart", 22, 280],
          ["touchmove", reverse ? 182 : 98, 280 + dy],
          ...retreat.map((x) => ["touchmove", x, 280]),
          ["touchend", retreat.at(-1) ?? 128, 280 + dy],
        ]) {
          const event = new Event(type, { bubbles: true });
          const touch = { clientX: x, clientY: y };
          Object.assign(event, {
            touches: type === "touchend" ? [] : [touch],
            changedTouches: [touch],
          });
          node.dispatchEvent(event);
        }
      };
      swipe(document.querySelector("#message-text"), 0);
      swipe(document.querySelector("#history"), 108);
      swipe(document.querySelector("#history"), 0, true);
      // The user backs off gradually while still past the distance threshold.
      // Observe history.back synchronously, before a real popstate can arrive.
      const back = history.back;
      let commits = 0;
      history.back = () => { commits++; };
      try {
        swipe(document.querySelector("#history"), 0, true, [174, 166, 158, 150]);
      } finally {
        history.back = back;
      }
      if (commits) throw Error("Gradual reversal navigated away from chat");
      if (history.state.view !== "chat")
        throw Error("Swipe consumed editing or scroll");
      swipe(document.querySelector("#history"), 0);
    });
    await translated.locator("#prefs-tab").click();
    await translated.locator("#preferences").waitFor();
    assert.equal(
      await translated.locator("#destinations [aria-current]").innerText(),
      "设置",
    );
    assert.equal(
      await translated
        .locator("#destinations")
        .evaluate((el) => el.getAnimations({ subtree: true }).length),
      0,
    );
    await capturePhone(translated, "settings-tab-zh");
    await translated.evaluate(() => {
      window.languageSession = true;
    });
    await translated.locator("#language").selectOption("en");
    await translated.locator('html[lang="en"] #preferences').waitFor();
    assert.equal(await translated.locator("#language").inputValue(), "en");
    await translated.locator("#language").selectOption("system");
    await translated.locator('html[lang="zh-Hans"] #preferences').waitFor();
    assert.ok(
      await translated.evaluate(
        () =>
          window.languageSession && document.documentElement.lang === "zh-Hans",
      ),
    );
    assert.equal(await translated.locator("#title").textContent(), "设置");
    console.log(
      "Passed language selection, system fallback and settings restoration.",
    );
  } finally {
    await translated.close();
  }
  const other = await context.newPage();
  try {
    await other.goto(origin + "/mesh-talk/pwa/");
    await other.locator("#choose:visible").waitFor();
    await other.locator("#recent").click();
    await other.locator("#message-text").waitFor();
    await page.locator("#return").click();
    await page.locator("#chats-tab").click();
    await search.fill("another window");
    const none = page.locator("#no-results");
    const recent = page.locator("#recent");
    await none.waitFor();
    await other.locator("#message-text").fill("From another window");
    await page.waitForFunction(
      () =>
        document.querySelector("#message-text").value === "From another window",
    );
    await recent.waitFor();
    assert.ok(await none.isHidden());
    await other.locator("#message-text").fill("Replacement draft");
    await none.waitFor();
    assert.ok(await recent.isHidden());
    await search.fill("replacement");
    await recent.waitFor();
    await page.locator("#people-tab").click();
    await search.fill("replacement");
    await none.waitFor();
    await page.locator("#chats-tab").click();
    await recent.waitFor();
    await other.locator("#message-text").fill("");
    await none.waitFor();
    assert.ok(await recent.isHidden());
    await page.locator("#clear-search").click();
    await recent.click();
    await page.locator("#message-text").waitFor();
    assert.equal(await page.locator("#message-text").inputValue(), "");
    console.log(
      "Passed live draft search across two windows and Contacts isolation.",
    );
  } finally {
    await other.close();
  }
  await page.locator("#message-text").fill("Previous saved version");
  await page.locator("#message-text:not([data-saving])").waitFor();
  await page.evaluate(() => {
    const put = IDBObjectStore.prototype.put;
    const add = IDBObjectStore.prototype.add;
    IDBObjectStore.prototype.add = function (...args) {
      if (this.name === "outbox") {
        IDBObjectStore.prototype.add = add;
        IDBObjectStore.prototype.put = put;
        document
          .querySelector("#message-text")
          .dispatchEvent(new Event("blur"));
        window.flushedDuringSend = true;
      }
      return add.apply(this, args);
    };
    IDBObjectStore.prototype.put = function (value, key) {
      if (typeof key === "string" && key.startsWith("draft/")) {
        throw new DOMException("No space", "QuotaExceededError");
      }
      return put.apply(this, arguments);
    };
  });
  await page.locator("#message-text").fill("Low storage");
  await page.getByText(/Storage full/).waitFor();
  await capture("quota");
  assert.equal(await page.locator("#message-text").inputValue(), "Low storage");
  await page.locator("#send").click();
  await page
    .locator("li.own")
    .filter({ hasText: "Low storage" })
    .getByText(/Delivered$/)
    .waitFor();
  assert.equal(await page.evaluate(() => window.flushedDuringSend), true);
  await page.reload();
  await page.locator("#message-text").waitFor();
  assert.equal(
    await page.locator("#message-text").inputValue(),
    "",
    "A superseded draft returned after delivery",
  );
  console.log(
    "Passed active draft notifications and delivery after draft quota failure.",
  );
  // A concurrent writer can commit before its broadcast reaches the editor.
  // Advance its revision without a notification, then submit the stale edit.
  await page.locator("#message-text").fill("Before concurrent edit");
  await page.locator("#message-text:not([data-saving])").waitFor();
  await page.evaluate(async () => {
    const { localPreference, saveDraft } = await import("./outbox.js");
    const { savedBinding } = await import("./device.js");
    const { hex } = await import("./wire.js");
    const peer = await localPreference("last-recipient");
    const key =
      "draft/" +
      hex((await savedBinding()).certificate.account_ed25519_pub) +
      "/" +
      peer.account +
      "/" +
      peer.device;
    const saved = await localPreference(key);
    await saveDraft(key, saved.revision, "Keep competing revision");
  });
  await page.locator("#message-text").fill("Send stale edit");
  await page.getByText(/Another window changed this draft/).waitFor();
  await page.locator("#send").click();
  await page
    .locator("li.own")
    .filter({ hasText: "Send stale edit" })
    .getByText(/Delivered$/)
    .waitFor();
  await page.waitForFunction(
    () =>
      document.querySelector("#message-text").value ===
      "Keep competing revision",
  );
  await page.reload();
  await page.locator("#message-text").waitFor();
  assert.equal(
    await page.locator("#message-text").inputValue(),
    "Keep competing revision",
  );
  console.log("Passed competing draft preservation through send and reload.");
  await page.evaluate(async () => {
    const { chatTools } = await import("./chat-tools.js");
    const copy = document.querySelector("main").cloneNode(true);
    const lookup = (id) =>
      copy.querySelector("#" + id) ||
      document.getElementById(id).cloneNode(true);
    const tools = chatTools(
      lookup,
      (en) => en,
      lookup("message-text"),
      () => {},
      () => {},
    );
    for (let i = 0; i < 36; i++) {
      tools.restoreQuote(i, "quote " + i);
      tools.enter(i);
      if (tools.submission("text").text !== "> quote " + i + "\ntext")
        throw Error("Quote restore");
    }
    tools.enter(34);
    if (tools.submission("text").text !== "text")
      throw Error("Retained inactive quote");
  });
  await page.locator("#message-text").fill("Unsent draft");
  await page.locator("#message-text:not([data-saving])").waitFor();
  assert.equal(
    await page.evaluate(async () => {
      const { openDatabase } = await import("./device.js");
      const db = await openDatabase();
      try {
        const store = db.transaction("identity").objectStore("identity");
        const records = await new Promise((resolve, reject) => {
          const request = store.getAll(
            IDBKeyRange.bound("draft/", "draft/\uffff"),
          );
          request.onsuccess = () => resolve(request.result);
          request.onerror = () => reject(request.error);
        });
        const { localPreference } = await import("./outbox.js");
        const { savedBinding } = await import("./device.js");
        const { hex } = await import("./wire.js");
        const peer = await localPreference("last-recipient");
        const name =
          "draft/" +
          hex((await savedBinding()).certificate.account_ed25519_pub) +
          "/" +
          peer.account +
          "/" +
          peer.device;
        const draft = await localPreference(name);
        return (
          draft?.text === "Unsent draft" &&
          records.some(
            (x) => x.encrypted && x.revision === draft.revision && !x.text,
          )
        );
      } finally {
        db.close();
      }
    }),
    true,
  );
  // Boot with a damaged but present script. In-app settings are unavailable.
  const linkedDevice = await page.locator("#device-id").textContent();
  const activeScope = await page.evaluate(async () => {
    const registration = await navigator.serviceWorker.ready;
    const cacheName = (await caches.keys()).find((key) =>
      key.startsWith("mesh-talk-pwa:" + registration.scope + ":"),
    );
    const cache = await caches.open(cacheName);
    if (
      (await cache.match("./recover.html")) ||
      (await cache.match("./recover.js"))
    )
      throw Error("Recovery must be independent");
    await cache.put(
      "./app.js",
      new Response("// damaged shell", {
        headers: { "Content-Type": "application/javascript" },
      }),
    );
    await (
      await caches.open("other-app")
    ).put("./unrelated", new Response("preserve"));
    return registration.scope;
  });
  await page.evaluate(() =>
    localStorage.setItem("mesh-talk.language", "zh-Hans"),
  );
  await page.reload();
  await page.locator("#launch a").waitFor();
  assert.ok(await page.locator("#compose").isHidden());
  assert.equal(await page.locator("html").getAttribute("lang"), "zh-Hans");
  assert.match(await page.locator("#launch").innerText(), /正在打开聊天/);
  await page.evaluate(() => localStorage.setItem("mesh-talk.language", "en"));
  await page.locator("#launch a").click();
  await page.locator("#restore:enabled").waitFor();
  await capture("recovery-entry");
  await page.locator("#restore").click();
  await page.getByText(/App files verified/).waitFor();
  assert.equal(
    await page.evaluate(
      async () => (await navigator.serviceWorker.ready).scope,
    ),
    activeScope,
  );
  assert.equal(
    await page.evaluate(async () => (await caches.match("./unrelated")).text()),
    "preserve",
  );
  await context.setOffline(true);
  await page.locator("a").click();
  await page.locator('#chats-tab[aria-current="page"]').waitFor();
  await page.locator("#recent").click();
  await page.locator("#compose:visible").waitFor();
  assert.equal(await page.locator("#device-id").textContent(), linkedDevice);
  await context.setOffline(false);
  console.log(
    "Passed independent recovery from a corrupt startup module and offline return with the same device.",
  );
  await checkRuntime("MT-PWA-017", "browser_runtime", async () => {
    assert.equal(
      await page.locator("#message-text").inputValue(),
      "Unsent draft",
    );
    await page.evaluate(async () => {
      const { saveDraft, localPreference } = await import("./outbox.js");
      const name = "draft/synthetic";
      const rev = await saveDraft(name, undefined, "one");
      const next = await saveDraft(name, rev, "two");
      let blocked = false;
      try {
        await saveDraft(name, rev, "");
      } catch {
        blocked = true;
      }
      if (!blocked || (await localPreference(name)).text !== "two")
        throw Error("Stale writer cleared draft");
      await saveDraft(name, next, "");
      const entries = [];
      try {
        for (let i = 0; i < 32; i++) {
          const key = "draft/test-limit-" + i;
          try {
            entries.push([key, await saveDraft(key, undefined, "test")]);
          } catch (error) {
            if (error.name !== "ConstraintError" || i !== 31) throw error;
            break;
          }
        }
        if (entries.length !== 31) throw Error("Draft cap missing");
      } finally {
        for (const [n, rev] of entries) await saveDraft(n, rev, "");
      }
    });
  });
  console.log(
    "Passed encrypted unsent draft recovery on reload and stale writer rejection.",
  );
  await page.locator("#return").click();
  await page.locator("#recent").getByText("Draft: Unsent draft").waitFor();
  await page.locator("#recent time[datetime]").waitFor();
  await checkRuntime("MT-PWA-028", "browser_runtime", async () => {
    assert.deepEqual(
      await page.locator("#scopes button").evaluateAll((buttons) =>
        buttons.map((button) => button.dataset.scope),
      ),
      ["all", "unread"],
    );
    await page.locator("#recent").waitFor();
    await capture("draft");
    await page.locator('[data-scope="unread"]').click();
    await page.locator("#scope-empty").waitFor();
    await capture("empty-filter");
    assert.ok(await page.locator("#recent").isHidden());
    await search.fill("unsent draft");
    await page.locator("#recent").waitFor();
    await page.locator("#clear-search").click();
    await page.locator("#scope-empty").waitFor();
    await page.locator('[data-scope="all"]').click();
    await page.locator("#recent").waitFor();
  });
  await page.locator("#people-tab").click();
  await page.locator("#recent").waitFor();
  await search.fill("Recip");
  await page.locator("#recent").click();
  await page.locator("#return").click();
  await page.locator("#people-tab[aria-current]").waitFor();
  assert.equal(await search.inputValue(), "Recip");
  await search.fill("unsent draft");
  await page.locator("#no-results").waitFor();
  const contactHelp = page.locator("#contact-help");
  await contactHelp.locator("summary").click();
  assert.match(await contactHelp.innerText(), /profile name/i);
  assert.match(await contactHelp.innerText(), /verified device/i);
  await page.locator("#chats-tab").click();
  assert.ok(await contactHelp.isHidden());
  assert.equal(await search.inputValue(), "");
  await search.fill("unsent draft");
  await page.locator("#recent").click();
  assert.ok(await page.locator("#dock").isHidden());
  assert.equal(
    await page.locator("#message-text").inputValue(),
    "Unsent draft",
  );
  await page.locator("#message-text").fill("");
  await page.locator("#reply-list").getByText("Got it, see you soon!", { exact: true }).waitFor();
  assert.equal(await page.locator("#pair").isVisible(), false);
  for (const width of [320, 390, 768]) {
    await page.setViewportSize({ width, height: width === 320 ? 568 : 844 });
    await page.waitForFunction(
      () => {
        const input = document
          .querySelector("#message-text")
          .getBoundingClientRect();
        const send = document.querySelector("#send").getBoundingClientRect();
        const list = document.querySelector("#reply-list");
        const bounds = list.getBoundingClientRect();
        const outgoing = list.querySelector("li.own").getBoundingClientRect();
        const incoming = list
          .querySelector("li:not(.own,.day)")
          .getBoundingClientRect();
        return (
          Math.abs(outgoing.right - bounds.right) < 1 &&
          Math.abs(incoming.left - bounds.left) < 1 &&
          document.documentElement.scrollWidth <= innerWidth &&
          input.bottom <= innerHeight &&
          input.left >= 0 &&
          input.right <= send.left &&
          send.right <= innerWidth &&
          send.width >= 44 &&
          send.height >= 44 &&
          input.width > 150
        );
      },
      null,
      { timeout: 3000 },
    );
  }
  await page.setViewportSize({ width: 390, height: 844 });
  // The online event can precede the LAN gateway becoming reachable.
  const reconnectText = "Offline restart recovery";
  await context.setOffline(true);
  await queue(reconnectText);
  const saved = await pending();
  assert.equal(saved.length, 1);
  await page.reload();
  await page.locator("#deliver:visible").waitFor();
  assert.deepEqual(await pending(), saved);
  await page.locator("#message-text").fill("Keep this draft");
  dropReconnect = true;
  // A gateway reconnect in an open chat must refresh the same directory
  // used by Contacts and account inbox notifications, without navigation.
  await page.evaluate(async () => {
    const { savedBinding } = await import("./device.js");
    const { hex } = await import("./wire.js");
    const { localPreference } = await import("./outbox.js");
    const key = "directory/" + hex((await savedBinding()).certificate.signature);
    await localPreference(key, { revision: 1, contacts: [] });
  });
  const resumedDirectory = page.waitForResponse(
    (r) => r.url() === gateway + "/v1/contacts" && r.request().method() === "POST" && r.ok(),
  );
  await context.setOffline(false);
  await resumedDirectory;
  await page.waitForFunction(async () => {
    const { savedBinding } = await import("./device.js");
    const { hex } = await import("./wire.js");
    const { localPreference } = await import("./outbox.js");
    const key = "directory/" + hex((await savedBinding()).certificate.signature);
    const current = await localPreference("last-recipient");
    return (await localPreference(key))?.contacts.some(p => p.device === current.device);
  });
  await page
    .locator("li.own")
    .filter({ hasText: reconnectText })
    .getByText(/Delivered$/)
    .waitFor();
  await checkRuntime("MT-PWA-018", "browser_runtime", async () => {
    assert.equal(dropReconnect, false);
    assert.deepEqual(await pending(), []);
    assert.equal(
      await page.locator("#message-text").inputValue(),
      "Keep this draft",
    );
  });
  await page.locator("#message-text").fill("");
  assert.equal(observed.get(reconnectText), 1);
  console.log(
    "Passed offline restart, first reconnect lost, automatic delivery and draft preservation.",
  );
  // Close the app before connectivity returns. No online event reaches the new page.
  await context.setOffline(true);
  await queue("Relaunch online");
  // Simulate an absent navigation hint. The sealed queue owns its destinations.
  const savedRecent = await page.evaluate(async () => {
    const { localPreference } = await import("./outbox.js");
    const peer = await localPreference("last-recipient");
    await localPreference("last-recipient", null);
    return peer;
  });
  await page.goto("about:blank");
  await context.setOffline(false);
  await page.goto(origin + "/mesh-talk/pwa/");
  await page.locator('#chats-tab[aria-current="page"]').waitFor();
  await waitForCommit(
    async () => (await pending()).length === 0,
    "Cold start left unsent messages without a selected recipient",
  );
  assert.equal(await page.locator("#chat").isVisible(), false);
  // A refreshed, signed row with local history is just as usable as the
  // cached row. Hold the desktop lookup unavailable and observe the real UI.
  await contact.waitFor();
  await page.locator('#contact-hint[data-cached="false"][data-state="ready"]')
    .waitFor({ state: "attached" });
  const lookupCount = recipientRequests;
  missingRecipient = true;
  try {
    await contact.click();
    await page.locator("#reply-list button").filter({hasText: "Relaunch online"}).waitFor({timeout: 5000});
    assert.ok(await page.locator("#message-text").isEditable());
    assert.equal(recipientRequests, lookupCount);
    await page.locator("#return").click();
    await page.locator("#recent").waitFor();
  } finally {
    missingRecipient = false;
  }
  await page.evaluate(async (peer) => {
    const { localPreference } = await import("./outbox.js");
    await localPreference("last-recipient", peer);
  }, savedRecent);
  await page.reload();
  await page.waitForFunction(
    () =>
      !document.querySelector("#settings").disabled &&
      !document.querySelector("#recent").hidden,
  );
  assert.equal(await page.locator("#chat").isVisible(), false);
  await page.locator("#recent").click();
  await page
    .locator("li.own")
    .filter({ hasText: "Relaunch online" })
    .getByText(/Delivered$/)
    .waitFor();
  assert.deepEqual(await pending(), []);
  assert.equal(observed.get("Relaunch online"), 1);
  await checkRuntime("MT-PWA-018", "backend_runtime", async () => {
    assert.equal(observed.get(reconnectText), 1);
  });
  console.log(
    "Passed cold online relaunch, stable message identity and refusal handling.",
  );
  if (process.env.PWA_TEST_OFFICE === "1") {
    // Exercise preflight failures before the desktop is stopped. Neither a
    // reload nor a second automatic submission may bypass the pause.
    for (const failure of ["denied", "proof"]) {
      const marker = "Paused preflight " + failure;
      assert.equal(
        await page.evaluate(
          async ({ failure, marker }) => {
            const { queueText, deliverPending, localPreference, pendingWork } =
              await import("./outbox.js");
            const { GatewayError } = await import("./recipient.js");
            const target = await localPreference("last-recipient");
            await queueText(target, marker, undefined, undefined, [
              "test-backup",
            ]);
            const reason =
              failure === "denied"
                ? new GatewayError("/v1/challenge", 403)
                : Error("Gateway identity changed");
            try {
              await deliverPending(undefined, target, {
                probe: async () => {
                  throw reason;
                },
              });
            } catch (error) {
              if (error !== reason) throw error;
            }
            return pendingWork(target);
          },
          { failure, marker },
        ),
        "manual",
      );
      await page.reload();
      await page
        .getByText("Sending paused. Check access and tap Retry.")
        .waitFor();
      if (failure === "denied") {
        const saved = await pending();
        assert.equal(saved.length, 1);
        // Stop a read behind the actual conversation lock, then lose the
        // network before it can issue a challenge. Recovery must still read.
        await page.evaluate(() => {
          const locks = navigator.locks;
          const request = locks.request.bind(locks);
          const original = window.fetch;
          window.afterSuspend = [];
          window.fetch = (...args) => {
            if (!navigator.onLine)
              window.afterSuspend.push(
                new URL(args[0], location.href).pathname,
              );
            return original(...args);
          };
          window.restoreNetwork = () => {
            window.fetch = original;
            delete navigator.onLine;
            window.dispatchEvent(new Event("online"));
            return window.afterSuspend;
          };

          locks.request = (name, ...args) => {
            if (!name.startsWith("mesh-talk-pwa/dm/"))
              return request(name, ...args);
            delete locks.request;
            void request(name, () => {
              Object.defineProperty(navigator, "onLine", {
                value: false,
                configurable: true,
              });
              window.dispatchEvent(new Event("offline"));
              window.lockSuspended = true;
            });
            return request(name, ...args);
          };
          document.getElementById("refresh").click();
        });
        await page.waitForFunction(
          () =>
            window.lockSuspended &&
            !document.getElementById("refresh").disabled,
        );
        assert.deepEqual(
          await page.evaluate(() => window.restoreNetwork()),
          [],
        );
        console.log(
          "Passed offline transition while waiting for conversation lock.",
        );
        peer.stdin.write("/account-msg " + account + " InboxDuringPause\n");
        await nextMatch(/from .*: (InboxDuringPause)$/);
        await page
          .locator("#reply-list")
          .getByText("InboxDuringPause", { exact: true })
          .waitFor({ timeout: 35000 });
        assert.deepEqual(await pending(), saved);
        assert.ok(await page.locator("#deliver").isVisible());
        assert.equal(observed.get(marker) ?? 0, 0);
        console.log(
          "Passed automatic inbox reads with the original send still paused.",
        );
      }
      await page.locator("#deliver").click();
      await page
        .locator("li.own")
        .filter({ hasText: marker })
        .getByText(/Delivered$/)
        .waitFor();
      assert.deepEqual(await pending(), []);
      if (failure === "denied") assert.equal(observed.get(marker), 1);
    }
    console.log("Passed durable denial and invalid preflight proof pauses.");
    const { verifyOffice } =
      await import("../validation/pwa-office-fixture.mjs");
    const httpOnly = process.env.PWA_TEST_GATEWAY_OUTAGE === "http-only";
    if (process.env.PWA_TEST_NATIVE_OFFICE === "1") {
      // A desktop with prior account fanout may already have initiated a
      // sending ratchet toward the phone before it publishes its first copy.
      const contact = await page.evaluate(async () => {
        const { localPreference } = await import("./outbox.js");
        return (await localPreference("last-recipient")).account;
      });
      assert.match(contact, /^[0-9a-f]{32}$/);
      child.stdin.write("/account-msg " + contact + " Desktop before office\n");
      await readMatch(peerLines, /(Desktop before office)/);
    }
    if (httpOnly) {
      httpUnavailable = true;
    } else {
      child.stdin.end("/quit\n");
      assert.deepEqual(await exited, [0, null]);
    }
    const restoreGateway = async (officePort) => {
      if (httpOnly) httpUnavailable = false;
      else await startGateway();
      if (officePort)
        child.stdin.write("/probe 127.0.0.1:" + officePort + "\n");
    };
    await verifyOffice(page, origin, tls, listen, {
      endpoint,
      restoreGateway,
      async verifySwitch(round) {
        const text = "Automatic route round " + round + ".";
        switchMessages.push(text);
        probe(peer, gatewayDiscovery);
        probe(child, port);
        const start = Date.now();
        await queue(text);
        await readMatch(peerLines, new RegExp("(" + text.slice(0, -1) + "[.])"));
        const receive = Date.now() - start;
        await page.locator("#reply-list li.own").filter({ hasText: text }).getByText(/Delivered$/).waitFor();
        assert.equal(observed.get(text), 1);
        return [receive, Date.now() - start];
      },
      forwardUpgrade,
      peer,
      peerLines,
      readMatch,
      account,
      cert,
    });
    if (process.env.PWA_TEST_NATIVE_OFFICE !== "1") await restoreGateway();
    else {
      // The office fixture has switched back to the paired computer and
      // stopped both relays. Exercise the same conversation without a retry.
      await page.locator("#close").click();
      await page.waitForFunction(() => history.state?.view === "chat");
      await discoverListener(
        peer,
        peerLines,
        gatewayDiscovery,
        gatewayListener,
        "Browser test",
      );
      await discoverRecipient();
      const returnText = "Return via paired computer";
      const returnStatus = () =>
        page.evaluate(async (text) => {
          const { accountChat } = await import("./recipient.js");
          const { localPreference, replies } = await import("./outbox.js");
          const contact = await localPreference("last-recipient");
          const local = (await replies(contact, false)).filter(
            (row) => row.own && row.text === text,
          );
          const history = await accountChat(contact);
          const matches = history.messages.filter(
            (row) => row.own && row.text === text,
          );
          return {
            local: local.length,
            gateway: matches.length,
            delivered: matches.some((row) => row.delivered),
            online: history.online,
          };
        }, returnText);
      const returned = page
        .locator("#reply-list li.own")
        .filter({ hasText: returnText });
      const reply = page.getByText("Reply after route change", { exact: true });
      // These isolated discovery ports do not share multicast heartbeats.
      // Maintain signed presence until both directions have completed.
      const heartbeat = setInterval(() => {
        probe(peer, gatewayDiscovery);
        probe(child, port);
      }, 5000);
      try {
        const sentAt = Date.now();
        await queue(returnText);
        const submittedMs = Date.now() - sentAt;
        await readMatch(peerLines, /(Return via paired computer)/);
        const receivedMs = Date.now() - sentAt;
        await returned.getByText(/Delivered$/).waitFor();
        console.log("Paired return timing", {
          submittedMs,
          receivedMs,
          deliveredMs: Date.now() - sentAt,
        });
        const status = await returnStatus();
        assert.equal(status.gateway, 1, "Expected one paired gateway history entry");
        assert.equal(status.local, 1, "Expected one local outgoing message");
        assert.ok(status.delivered, "Expected the gateway to record delivery");
        peer.stdin.write(
          "/account-msg " + account + " Reply after route change\n",
        );
        assert.equal(
          await readMatch(
            peerLines,
            /(account message sent|account send failed:.*)/,
          ),
          "account message sent",
        );
        // Record the gateway arrival separately from the foreground timer.
        const started = Date.now();
        const reads = [];
        function recordRead(response) {
          if (response.url().endsWith("/v1/account-chat"))
            reads.push([Date.now() - started, response.status()]);
        }
        page.on("response", recordRead);
        try {
          await nextMatch(/from .*: (Reply after route change)$/);
          console.log(
            "Gateway received route change reply after ms",
            Date.now() - started,
          );
          await reply.waitFor({ timeout: 35000 });
        } finally {
          page.off("response", recordRead);
          console.log(
            "Foreground account reads (ms, status)",
            JSON.stringify(reads),
          );
        }
      } catch (error) {
        console.log("Paired return failure", {
          pending: await pending().then((rows) => rows.length, () => null),
          observed: observed.get(returnText) ?? 0,
          ...(await returnStatus().catch(() => ({ unavailable: true }))),
        });
        throw error;
      } finally {
        clearInterval(heartbeat);
      }
      const rounds = Number(process.env.PWA_TEST_RECONNECT_ROUNDS ?? 1);
      assert.ok(Number.isSafeInteger(rounds) && rounds >= 1 && rounds <= 60);
      const desktopRead = () =>
        page.waitForResponse(
          (response) =>
            response.url().endsWith("/v1/account-chat") && response.ok(),
          { timeout: 45000 },
        );
      for (let round = 0; round < rounds; round++) {
        await context.setOffline(true);
        await page.reload();
        await page.locator("#compose:visible").waitFor();
        await reply.waitFor();
        await Promise.all([desktopRead(), context.setOffline(false)]);
        // Opt-in soak runs must also see the next automatic foreground read.
        if (rounds > 1) await desktopRead();
        await returned.getByText(/Delivered$/).waitFor();
        const messages = await page.locator("#reply-list li").allTextContents();
        let previous = -1;
        for (const text of [
          "Offline custody via public office",
          "Direct native office delivery",
          "Direct native office reply",
          "Return via paired computer",
          "Reply after route change",
        ]) {
          const matches = messages
            .map((message, index) => (message.includes(text) ? index : -1))
            .filter((index) => index >= 0);
          assert.equal(matches.length, 1, text);
          assert.ok(matches[0] > previous, text);
          previous = matches[0];
        }
        assert.deepEqual(await pending(), []);
      }
      for (const text of switchMessages) assert.equal(observed.get(text), 1, text);
      await checkRuntime("MT-PWA-021", "backend_runtime", async () => {
        assert.equal(observed.get("Return via paired computer"), 1);
      });
      console.log(
        "Passed two-way chat on return to PC and ordered, duplicate-free history across",
        rounds,
        "offline reloads.",
      );
      assert.equal(observed.get("Offline custody via public office"), 1);
      assert.equal(observed.get("Automatic office retry"), 1);
      assert.equal(observed.get("Confirmed legacy change"), 1);
      assert.equal(
        observed.get("Direct native office delivery"),
        1,
        "one visible message after cross-office retry",
      );
    }
    console.log(
      "Passed office custody and retrieval across Worker restart with " +
        (httpOnly
          ? "only desktop HTTP unavailable."
          : "the desktop node stopped."),
    );
  }
  if (await page.locator("#details").isVisible())
    await page.locator("#close").click();
  // Independent browser storage and keys, with the same signed desktop source.
  const siblingContext = await browser.newContext(contextOptions);
  try {
    const sibling = await siblingContext.newPage();
    await sibling.goto(origin + "/mesh-talk/pwa/");
    await sibling.locator("#manual summary").click();
    await sibling.locator("#invitation").fill(await invite());
    await sibling.locator("#pair button").click();
    await sibling.locator("#contacts button").filter({hasText:"Recipient"}).waitFor();
    const projection = async (client) => client.evaluate(async () => {
      const { savedBinding, deviceId, loadDevice } = await import("./device.js");
      const { hex } = await import("./wire.js");
      const { localPreference } = await import("./outbox.js");
      const { certificate } = await savedBinding();
      const list = await localPreference("directory/" + hex(certificate.signature));
      return { account: hex(certificate.account_ed25519_pub),
        device: await deviceId(await loadDevice()), contacts: list.contacts.map(p => p.device) };
    });
    await checkRuntime("MT-PWA-001", "backend_runtime", async () => {
      const a = await projection(page), b = await projection(sibling);
      assert.equal(a.account, b.account);
      assert.notEqual(a.device, b.device);
      assert.ok(a.contacts.includes(recipientId) && b.contacts.includes(recipientId));
    });
    // Two installation origins in the same browser use the same gateway
    // and contact source, with independent device storage and one-use codes.
    const preview = await siblingContext.newPage();
    const next = JSON.parse(await invite());
    await preview.goto(previewOrigin + qr.slice(origin.length).replace(code, next.code));
    await preview.locator("#scan-host:visible").waitFor();
    assert.equal(preview.url(), previewOrigin + "/mesh-talk/pwa/");
    await preview.locator("#pair button").click();
    await preview.locator("#contacts button").filter({hasText:"Recipient"}).waitFor();
    const primary = await projection(sibling);
    const secondary = await projection(preview);
    assert.equal(primary.account, secondary.account);
    assert.notEqual(primary.device, secondary.device);
    assert.ok(secondary.contacts.includes(recipientId));
    assert.equal(await preview.evaluate(async () => {
      const {savedBinding} = await import("./device.js");
      return (await savedBinding()).gateway;
    }), gateway);
    await preview.close();
    await sibling.bringToFront();
    await sibling.locator("#people-tab").click();
    await sibling.locator("#reload-contacts").click();
    await sibling.locator("#reload-contacts:enabled").waitFor();
    assert.equal((await projection(sibling)).device, primary.device);
    assert.ok(await sibling.locator("#contacts button").filter({hasText:"Recipient"}).isVisible());
    console.log("Passed independent phones sharing the verified desktop directory.");
    console.log("Passed simultaneous PWA origins with one desktop and separate device keys.");
  } finally {
    await siblingContext.close();
    await page.bringToFront();
  }
  const revoked = await page.locator("#device-id").textContent();
  await checkRuntime("MT-PWA-023", "backend_runtime", async () => {
    child.stdin.write("/pwa-revoke " + revoked.trim() + "\n");
    await nextMatch(/(browser gateway access revoked)/);
    if (await page.locator("#chat").isVisible())
      await page.locator("#return").click();
    else {
      await page.locator("#people-tab").click();
      await page.locator("#reload-contacts").click();
    }
    // A concurrent chat read can also receive 403. Only the visible directory
    // response proves that the revoked device cannot refresh its contacts.
    await page
      .locator("#recipient-status")
      .getByText(/contact permissions.*403/)
      .waitFor();
    assert.equal(await page.locator("#contacts button").count(), 0);
  });
  assert.deepEqual(errors, []);
  await verifyPhoneAudit();
  console.log(
    "Passed durable message queue, cross-origin HTTPS enrollment, denied proof, lost response recovery, single use, signed native recipient discovery, two-way native DM delivery, retry after a tampered desktop response, and offline reload.",
  );
  complete = true;
} catch (error) {
  recordFailure(error, "enrollment");
  throw error;
} finally {
  let cleaned = false;
  try {
    await cleanup();
    cleaned = true;
  } catch (error) {
    recordFailure(error, "cleanup");
    throw error;
  } finally {
    finishReport(complete && cleaned);
  }
}

async function cleanup() {
  await browser?.close();
  for (const server of servers) {
    server.closeAllConnections();
    server.close();
  }
  if (peer && peer.exitCode === null && peer.signalCode === null && peer.pid) {
    peer.stdin.end("/quit\n");
    const watchdog = setTimeout(() => peer.kill(), 8000);
    try {
      await peerExit;
    } finally {
      clearTimeout(watchdog);
    }
  }
  if (
    child &&
    child.exitCode === null &&
    child.signalCode === null &&
    child.pid
  ) {
    child.stdin.end("/quit\n");
    const watchdog = setTimeout(() => child.kill(), 8000);
    try {
      await exited;
    } finally {
      clearTimeout(watchdog);
    }
  }
  await rm(dir, { recursive: true, force: true });
}

async function verifyDesktopRecovery(browser, options, origin, gateway, used, invite, enrollments) {
  const desktop = await browser.newPage({
    ...options, serviceWorkers: "block", viewport: { width: 1152, height: 710 },
    userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) Chrome/150.0.0.0 Safari/537.36",
  });
  desktop.setDefaultTimeout(12000);
  const home = origin + "/mesh-talk/pwa/";
  const local = "https://desktop.local:8877";
  const link = ({ code, account, source }) => home + "#link=" + [
    code, ...[account, source.ed25519_pub, source.x25519_pub].map(bytes => Buffer.from(bytes).toString("hex")), local,
  ].join(".") + "&tls=none";
  try {
    await desktop.route(home + "legacy.html", r => r.fulfill({ contentType: "text/html", body: "<!doctype html>" }));
    await desktop.goto(home + "legacy.html");
    const oldId = await desktop.evaluate(async (useNativeExchange) => {
      const { result, committed } = await import("./message-storage.js");
      const { deviceId } = await import("./device.js");
      const signing = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
      // Chrome used native keys. WebKit can generate those keys but some
      // versions cannot read them back from IndexedDB. Its v1 installations
      // used wrapped keys. verifyDeviceUpgrades covers unreadable records.
      const { createExchangePair } = await import("./wire.js");
      const exchange = useNativeExchange
        ? await crypto.subtle.generateKey("X25519", false, ["deriveBits"])
        : (await createExchangePair()).storage;
      const request = indexedDB.open("mesh-talk-pwa-devices", 1);
      request.onupgradeneeded = () => request.result.createObjectStore("identity");
      const db = await result(request);
      const tx = db.transaction("identity", "readwrite");
      tx.objectStore("identity").put({ signing, exchange }, "local");
      await committed(tx);
      db.close();
      return deviceId({ signing });
    }, browser.browserType().name() === "chromium");
    await desktop.addInitScript(({ local, gateway }) => {
      const send = window.fetch.bind(window);
      window.fetch = (url, init) => {
        if (new URL(url, location.href).origin !== local) return send(url, init);
        if (window.unreachable || (window.contactsOffline && String(url) === local + "/v1/contacts"))
          return Promise.reject(new TypeError("Network error"));
        return send(String(url).replace(local, gateway), init);
      };
    }, { local, gateway });
    const submit = desktop.locator("#pair button");
    const guide = desktop.locator("#pair-guide");
    const start = enrollments();
    await desktop.goto(link(used));
    await desktop.evaluate(() => { window.unreachable = true; });
    await submit.click();
    await guide.waitFor();
    assert.equal(await guide.locator("a").getAttribute("href"), local + "/");
    assert.ok(!(await guide.textContent()).includes(used.code));
    assert.match(await guide.textContent(), /Chrome and Edge.*server\.der/);
    await desktop.evaluate(() => { window.unreachable = false; });
    await submit.filter({ hasText: "Test connection" }).click();
    await desktop.locator("#scan-note").filter({ hasText: "Computer verified" }).waitFor();
    assert.equal(enrollments(), start);
    await submit.click();
    await desktop.locator("#qr-feedback").filter({ hasText: "Closing the window cancels" }).waitFor();
    assert.ok(await desktop.locator("#choose-qr").isVisible());
    assert.ok(await guide.isHidden());
    await desktop.goto("about:blank");
    await desktop.goto(link(JSON.parse(await invite())));
    await desktop.evaluate(() => { window.contactsOffline = true; });
    await submit.click();
    await desktop.locator("#choose").waitFor();
    await desktop.locator('#contact-hint[data-state="failed"][data-unreachable]').waitFor();
    await desktop.evaluate(() => { window.contactsOffline = false; });
    await desktop.locator("#directory-retry").click();
    await desktop.locator('#contact-hint:is([data-state="ready"],[data-state="empty"])').waitFor();
    assert.ok(await desktop.locator("#directory-retry").isHidden());
    assert.equal(await desktop.locator("#recipient-status").textContent(), "");
    assert.equal(enrollments(), start + 2);
    assert.equal(await desktop.evaluate(async () => {
      const { deviceId, loadDevice, savedBinding } = await import("./device.js");
      if (!(await savedBinding())) throw Error("Missing desktop binding");
      return deviceId(await loadDevice());
    }), oldId);
    console.log("Passed legacy desktop identity, signed connection-only check, used-code refusal, fresh pairing and first contact retry.");
  } finally {
    await desktop.close();
  }
}
