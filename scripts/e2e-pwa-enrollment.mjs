// Run from the repository root with a built mesh-talk-node and frontend Playwright.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { request } from "node:http";
import { createServer } from "node:https";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import {
  chromium,
  webkit,
} from "../frontend/node_modules/playwright/index.mjs";
import { buildPublicSite } from "../tools/help/build-site.mjs";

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

async function listen(server) {
  servers.push(server);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return "https://localhost:" + server.address().port;
}

try {
  await buildPublicSite({ out: join(dir, "site") });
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
  const contextOptions = { ignoreHTTPSErrors: useWebKit };
  browser = useWebKit
    ? await webkit.launch()
    : await chromium.launch({
        channel: process.env.PWA_TEST_BROWSER_CHANNEL || undefined,
        args: [
          "--ignore-certificate-errors-spki-list=" +
            createHash("sha256").update(spki).digest("base64"),
        ],
      });

  const origin = await listen(
    createServer(tls, async (req, res) => {
      const match = /^\/mesh-talk\/pwa\/([a-z0-9.-]*)$/i.exec(req.url);
      if (!match || match[1].startsWith(".")) return res.writeHead(404).end();
      if (match[1] === "index.html") {
        return res.writeHead(307, { Location: "/mesh-talk/pwa/" }).end();
      }
      const name = match[1] || "index.html";
      const types = {
        js: "application/javascript",
        html: "text/html",
        png: "image/png",
        webmanifest: "application/manifest+json",
      };
      try {
        const body = await readFile(join(dir, "site", "pwa", name));
        res
          .writeHead(200, { "Content-Type": types[name.split(".").pop()] })
          .end(body);
      } catch {
        res.writeHead(404).end();
      }
    }),
  );
  for (const blocked of ["IndexedDB", "Web Locks"]) {
    const restricted = await browser.newContext(contextOptions);
    try {
      await restricted.addInitScript((name) => {
        const [owner, key] =
          name === "IndexedDB" ? [window, "indexedDB"] : [navigator, "locks"];
        Object.defineProperty(owner, key, { value: undefined });
      }, blocked);
      const page = await restricted.newPage();
      await page.goto(origin + "/mesh-talk/pwa/");
      await page
        .getByText("This browser session blocks " + blocked + ".", {
          exact: false,
        })
        .waitFor();
      assert.equal(await page.locator("#pair").isVisible(), false);
      assert.equal(await page.locator("#pair button").isEnabled(), false);
      assert.equal(await page.locator("#device-id").innerText(), "Unavailable");
    } finally {
      await restricted.close();
    }
  }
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
    assert.equal(await page.locator("#device-id").innerText(), "Unavailable");
  } finally {
    await legacy.close();
  }
  const damaged = await browser.newContext(contextOptions);
  try {
    const page = await damaged.newPage();
    await page.goto(origin + "/mesh-talk/pwa/");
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
    assert.equal(await page.locator("#device-id").innerText(), "Unavailable");
  } finally {
    await damaged.close();
  }
  let upstreamPort;
  let httpUnavailable = false;
  const alteredReplies = new Map();
  let loseNextConfirmation = true;
  const gateway = await listen(
    createServer(tls, (req, res) => {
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
            req.method === "POST" &&
            reply.statusCode === 200
          ) {
            loseNextConfirmation = false;
            reply.resume();
            res.writeHead(503, { "Access-Control-Allow-Origin": origin }).end();
            return;
          }
          const alter = alteredReplies.get(req.url);
          if (alter && req.method !== "OPTIONS" && reply.statusCode === 200) {
            const chunks = [];
            for await (const chunk of reply) chunks.push(chunk);
            const body = JSON.stringify(
              alter(JSON.parse(Buffer.concat(chunks))),
            );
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
    }),
  );
  let lines;
  const nextMatch = (pattern) => readMatch(lines, pattern);
  async function startGateway() {
    child = spawn(
      resolve(process.env.MESH_TALK_NODE || "target/debug/mesh-talk-node"),
      [
        "--name",
        "Browser test",
        "--keystore",
        join(dir, "profile/device"),
        "--password",
        "test-only",
        "--discovery-port",
        "0",
        "--pwa-port",
        "0",
        "--pwa-url",
        gateway,
        "--pwa-origin",
        origin,
      ],
      { stdio: ["pipe", "pipe", "inherit"] },
    );
    exited = once(child, "exit");
    lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
    upstreamPort = Number(
      await nextMatch(/browser gateway listening on 127\.0\.0\.1:(\d+)/),
    );
  }
  await startGateway();
  async function invite() {
    child.stdin.write("/pwa-invite\n");
    return nextMatch(/^(\{.*\})$/);
  }
  const invitation = await invite();
  const context = await browser.newContext({
    ...contextOptions,
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
  });
  context.setDefaultTimeout(15000);
  const page = await context.newPage();
  await page.goto(origin + "/mesh-talk/pwa/");
  async function submit(text) {
    await page.locator("#invitation").fill(text);
    await page.locator("#pair button").click();
  }
  httpUnavailable = true;
  await submit(invitation);
  await page
    .getByText(/Could not reach the desktop gateway over HTTPS/)
    .waitFor();
  assert.equal(loseNextConfirmation, true);
  httpUnavailable = false;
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
  const replacement = await invite();
  assert.notEqual(JSON.parse(replacement).code, JSON.parse(invitation).code);
  await submit(replacement);
  const linked = page.getByText("Linked via " + gateway, { exact: true });
  await linked.waitFor();
  await submit(replacement);
  await page.getByText(/Pairing failed.*declined/).waitFor();
  const socket = createSocket("udp4");
  socket.bind(0, "127.0.0.1");
  await once(socket, "listening");
  const port = socket.address().port;
  await new Promise((done) => socket.close(done));
  peer = spawn(
    resolve(process.env.MESH_TALK_NODE || "target/debug/mesh-talk-node"),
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
  const peerLines = createInterface({ input: peer.stdout })[
    Symbol.asyncIterator
  ]();
  const recipientId = await readMatch(
    peerLines,
    /node ([0-9a-f]{32}) listening/,
  );
  child.stdin.write("/probe 127.0.0.1:" + port + "\n");
  const poll = setInterval(() => child.stdin.write("/peers\n"), 250);
  try {
    await nextMatch(new RegExp("peer (" + recipientId + ") Recipient"));
  } finally {
    clearInterval(poll);
  }
  const recipientUrl = gateway + "/v1/recipient";
  async function lookup(id) {
    await page.locator("#recipient-id").fill(id);
    await page.getByRole("button", { name: "Find recipient" }).click();
  }
  alteredReplies.set("/v1/challenge", (result) => ({
    ...result,
    signature: "00".repeat(64),
  }));
  let recipientRequests = 0;
  page.on("request", (request) => {
    if (request.url() === recipientUrl) recipientRequests++;
  });
  await lookup(recipientId);
  await page.getByText("Gateway identity changed", { exact: true }).waitFor();
  assert.equal(recipientRequests, 0);
  alteredReplies.delete("/v1/challenge");
  await lookup("0".repeat(32));
  await page
    .getByText("Device unavailable through this gateway", { exact: true })
    .waitFor();
  alteredReplies.set("/v1/recipient", (result) => {
    result.x25519_pub[0] ^= 1;
    return result;
  });
  await lookup(recipientId);
  await page
    .getByText("Recipient signature verification failed", { exact: true })
    .waitFor();
  alteredReplies.delete("/v1/recipient");
  const proof = page.waitForRequest(
    (r) => r.url() === recipientUrl && r.method() === "POST",
  );
  await lookup(recipientId);
  await page.getByText(/Recipient · Account [a-f0-9]{32}/).waitFor();
  const replay = await page.evaluate(
    async ({ url, body }) =>
      (
        await fetch(url, {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body,
        })
      ).status,
    { url: recipientUrl, body: (await proof).postData() },
  );
  assert.equal(replay, 403);
  async function queue(text, tab = page) {
    await tab.locator("#message-text").fill(text);
    await tab.getByRole("button", { name: "Queue message" }).click();
    await tab.getByText("Queued on this device for Recipient.").waitFor();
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
  await queue("First signed message");
  const first = await pending();
  assert.equal(first.length, 1);
  await page.reload();
  await linked.waitFor();
  await lookup(recipientId);
  await page.getByText(/Recipient · Account [a-f0-9]{32}/).waitFor();
  const otherTab = await context.newPage();
  try {
    await otherTab.goto(origin + "/mesh-talk/pwa/");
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
  await linked.waitFor();
  assert.deepEqual(await pending(), second);
  await context.setOffline(false);
  alteredReplies.set("/v1/submit", () => "00".repeat(64));
  await page.getByRole("button", { name: "Send pending messages" }).click();
  await page.getByText(/Invalid recipient delivery receipt/).waitFor();
  assert.deepEqual(await pending(), second);
  alteredReplies.delete("/v1/submit");
  await page.getByRole("button", { name: "Send pending messages" }).click();
  await page
    .getByText("Recipient confirmed delivery of 3 message(s).")
    .waitFor();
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
  peer.stdin.write("/account-msg " + account + " Native reply for phone\n");
  await readMatch(
    peerLines,
    /(account message sent|account send failed:.*)/,
  ).then((line) => assert.equal(line, "account message sent"));
  await lookup(recipientId);
  await page.getByText(/Recipient · Account [a-f0-9]{32}/).waitFor();
  alteredReplies.set("/v1/pull", (wire) => {
    assert.ok(wire.length > 128);
    return wire.slice(0, -2) + (wire.endsWith("00") ? "ff" : "00");
  });
  await page.getByRole("button", { name: "Check replies" }).click();
  await page.getByText("Invalid reply signature", { exact: true }).waitFor();
  alteredReplies.delete("/v1/pull");
  await page.waitForFunction(
    () => !document.getElementById("refresh").disabled,
  );
  await page.evaluate(() =>
    document.dispatchEvent(new Event("visibilitychange")),
  );
  await page.getByText("Native reply for phone", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Check replies" }).click();
  await page.waitForFunction(
    () => !document.getElementById("refresh").disabled,
  );
  assert.equal(
    await page.getByText("Native reply for phone", { exact: true }).count(),
    1,
  );

  await page.reload();
  await linked.waitFor();
  await lookup(recipientId);
  await page.getByText("Native reply for phone", { exact: true }).waitFor();
  await queue("Reply after receiving a native message");
  await page.getByRole("button", { name: "Send pending messages" }).click();
  await page
    .getByText("Recipient confirmed delivery of 1 message(s).")
    .waitFor();
  if (process.env.PWA_TEST_OFFICE === "1") {
    const { verifyOffice } =
      await import("./validation/pwa-office-fixture.mjs");
    const httpOnly = process.env.PWA_TEST_GATEWAY_OUTAGE === "http-only";
    if (httpOnly) {
      httpUnavailable = true;
    } else {
      child.stdin.end("/quit\n");
      assert.deepEqual(await exited, [0, null]);
    }
    await verifyOffice(page, origin, tls, listen, {
      peer,
      peerLines,
      readMatch,
      account,
      cert,
    });
    if (httpOnly) httpUnavailable = false;
    else await startGateway();
    console.log(
      "Passed browser deposit and incremental retrieval across Worker restart while the desktop HTTP gateway was unreachable.",
    );
  }
  const revoked = await page.locator("#device-id").innerText();
  child.stdin.write("/pwa-revoke " + revoked.trim() + "\n");
  await nextMatch(/(browser gateway access revoked)/);
  await lookup(recipientId);
  await page
    .getByText("Gateway declined the request", { exact: true })
    .waitFor();
  console.log(
    "Passed durable message queue, cross-origin HTTPS enrollment, denied proof, lost response recovery, single use, signed native recipient discovery, two-way native DM delivery, retry after a forged receipt, and offline reload.",
  );
} finally {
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
