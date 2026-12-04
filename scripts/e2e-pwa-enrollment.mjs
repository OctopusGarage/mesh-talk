// Run from the repository root with a built mesh-talk-node and frontend Playwright.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, readFile, rm } from "node:fs/promises";
import { request } from "node:http";
import { createServer } from "node:https";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { chromium } from "../frontend/node_modules/playwright/index.mjs";
import { buildPublicSite } from "../tools/help/build-site.mjs";

const dir = await mkdtemp(join(tmpdir(), "mesh-talk-browser-enrollment-"));
const servers = [];
let browser;
let child;
let exited;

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
  browser = await chromium.launch({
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
  let upstreamPort;
  let loseNextConfirmation = true;
  const gateway = await listen(
    createServer(tls, (req, res) => {
      const upstream = request(
        {
          hostname: "127.0.0.1",
          port: upstreamPort,
          path: req.url,
          method: req.method,
          headers: req.headers,
        },
        (reply) => {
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
          res.writeHead(reply.statusCode, reply.headers);
          reply.pipe(res);
        },
      );
      upstream.on("error", () => res.writeHead(502).end());
      req.pipe(upstream);
    }),
  );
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
  const lines = createInterface({ input: child.stdout })[
    Symbol.asyncIterator
  ]();
  async function nextMatch(pattern) {
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(
        () => reject(Error("Timed out waiting for node output")),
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
  upstreamPort = Number(
    await nextMatch(/browser gateway listening on 127\.0\.0\.1:(\d+)/),
  );
  async function invite() {
    child.stdin.write("/pwa-invite\n");
    return nextMatch(/^(\{.*\})$/);
  }
  const invitation = await invite();
  const context = await browser.newContext();
  context.setDefaultTimeout(15000);
  const page = await context.newPage();
  await page.goto(origin + "/mesh-talk/pwa/");
  async function submit(text) {
    await page.locator("#invitation").fill(text);
    await page.locator("#pair button").click();
  }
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
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  await context.setOffline(true);
  await page.reload();
  await linked.waitFor();
  console.log(
    "Passed cross-origin HTTPS enrollment, denied proof, lost response recovery, single use, and offline reload.",
  );
} finally {
  await browser?.close();
  for (const server of servers) {
    server.closeAllConnections();
    server.close();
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
