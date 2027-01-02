import { checkRuntime } from "../evals/pwa-runtime.mjs";
import { capturePhone, openChatConnections, openManualTransfer } from "./pwa-capture.mjs";
// HTTPS façade over the local Workers runtime. Chromium trusts only the test
// certificate installed by the enclosing enrollment scenario.
import { once } from "node:events";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import assert from "node:assert/strict";
import { createServer } from "node:https";
import {
  createHash,
  randomUUID,
  sign,
  verify,
  createPublicKey,
} from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { createRequire } from "node:module";
const require = createRequire(
  new URL("../../services/public-post-office/package.json", import.meta.url),
);
const { Miniflare, convertV4MiniflareOptions } = require("miniflare");

// Keep the same module descriptors for the source and the built Worker.
// Miniflare 5 shares one persistence root across the workers in a fixture.
export function startOfficeRuntime({
  source,
  bindings,
  resourcePersistencePath,
  operator,
}) {
  const office = {
    ...source,
    name: "office",
    compatibilityDate: "2026-07-01",
    durableObjects: { MAIL: { className: "AccountMail", useSQLite: true } },
    bindings,
  };
  const workers = operator
    ? [{ ...office, routes: ["office.test/*"] }, operator]
    : [office];
  return new Miniflare(
    convertV4MiniflareOptions({ workers, resourcePersistencePath }),
  );
}

// Miniflare resolves the same source imports as the deployed worker.
export async function officeModules() {
  const modulesRoot = fileURLToPath(new URL("../../", import.meta.url));
  const path = join(modulesRoot, "services/public-post-office/worker.mjs");
  const binding = join(
    modulesRoot,
    "packages/web-protocol/generated/mesh_talk_protocol_bg.wasm",
  );
  if (process.env.PWA_TEST_OFFICE_BUNDLE === "1") {
    // Exercise the actual cf output, including its hashed module specifier.
    const dir = join(
      modulesRoot,
      "services/public-post-office/.cloudflare/output/v1/workers/default",
    );
    const { manifest } = JSON.parse(
      await readFile(join(dir, "worker.config.json"), "utf8"),
    );
    const entries = Object.entries(manifest.modules);
    assert.equal(entries.length, 1);
    const [[asset, descriptor]] = entries;
    assert.equal(descriptor.type, "wasm");
    assert.match(asset, /^assets\/mesh_talk_protocol_bg-[\w-]+\.wasm$/);
    const bundle = join(dir, "bundle");
    assert.deepEqual(
      await readFile(join(bundle, asset)),
      await readFile(binding),
    );
    return {
      modulesRoot: bundle,
      modules: [
        { type: "ESModule", path: join(bundle, manifest.mainModule) },
        { type: "CompiledWasm", path: join(bundle, asset) },
      ],
    };
  }
  const { outputFiles } = await require("esbuild").build({
    entryPoints: [path],
    bundle: true,
    write: false,
    platform: "browser",
    format: "esm",
    external: ["cloudflare:workers", "node:crypto", "*.wasm"],
  });
  return {
    modulesRoot,
    modules: [
      { type: "ESModule", path, contents: outputFiles[0].text },
      { type: "CompiledWasm", path: binding },
    ],
  };
}

export function nativeOfficeAdapter(urlBase) {
  const { WebSocket } = require("ws");
  // Keep the same private TLS, disruption and receipt probes for both hosts.
  return {
    async dispatchFetch(url, init) {
      const path = new URL(url).pathname;
      if (init.method === "POST")
        return fetch(urlBase + path, {
          method: "POST",
          headers: { "Content-Type": "application/json", ...(init.headers.origin ? { Origin: init.headers.origin } : {}) },
          body: init.body,
          signal: AbortSignal.timeout(5000),
        });
      const socket = new WebSocket(
        urlBase.replace("http:", "ws:") + path,
        init.headers["sec-websocket-protocol"].split(/,\s*/),
        { origin: init.headers.origin },
      );
      socket.once("open", () => socket.pause());
      socket.accept = () => socket.resume();
      await once(socket, "open");
      return { webSocket: socket };
    },
  };
}

export async function prepareOffice(tls, listen) {
  const endpoint = {
    requests: 0,
    unverifiedRequests: 0,
    deposits: 0,
    depositIds: [],
    presenceReads: 0,
    inventoryReads: 0,
    presenceReplies: 0,
    broadcastUploads: 0,
    broadcastDownloads: 0,
    socketBroadcastUploads: 0,
    socketProofs: 0,
    viewerForwards: 0,
  };
  const keys = await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ]);
  const raw = async (format, key) =>
    Buffer.from(await crypto.subtle.exportKey(format, key)).toString("hex");
  const key = await raw("raw", keys.publicKey),
    secret = await raw("pkcs8", keys.privateKey);
  const server = createServer(tls, async (req, res) => {
    try {
      endpoint.requests++;
      if (req.method === "POST" && req.url === "/v1/deposit")
        endpoint.deposits++;
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = Buffer.concat(chunks);
      if (
        req.method === "POST" &&
        req.url === "/v1/presence-bridge" &&
        JSON.parse(body).packet === "{}"
      )
        endpoint.presenceReads++;
      if (
        req.method === "POST" &&
        req.url === "/v1/presence-bridge" &&
        JSON.parse(body).packet === '{"discover":true}'
      )
        endpoint.inventoryReads++;
      if (req.method === "POST" && req.url === "/v1/read" && endpoint.trackRead)
        endpoint.trackRead(JSON.parse(body).after);
      if (
        !endpoint.worker &&
        (req.url !== "/v1/identity" ||
          (req.method !== "OPTIONS" &&
            (req.method !== "POST" ||
              !/^\{"client":"[0-9a-f]{64}"\}$/.test(body.toString()))))
      )
        endpoint.unverifiedRequests++;
      if (req.method === "POST" && req.url === "/v1/deposit")
        endpoint.depositIds.push(JSON.parse(body).event.slice(0, 64));
      // Simulate losing the history upload before custody, including the
      // manual replay after restart. The recipient mailbox stays reachable.
      if (
        endpoint.dropHistoryUploads &&
        req.method === "POST" &&
        req.url === "/v1/deposit" &&
        JSON.parse(body).mailbox === endpoint.historyMailbox
      ) {
        endpoint.historyWires.push(JSON.parse(body).event);
        res.writeHead(503);
        res.end();
        return;
      }
      const response = await endpoint.worker.dispatchFetch(
        "https://office.test" + req.url,
        {
          method: req.method,
          headers: req.headers,
          ...(body.length ? { body } : {}),
        },
      );
      if (req.method === "POST" && req.url === "/v1/presence-bridge") {
        const packet = JSON.parse(JSON.parse(body).packet);
        if (packet.directoryTicket) endpoint.viewerForwards++;
        if (packet.broadcast === 1 && response.ok) {
          endpoint.broadcastUploads += packet.peers.length;
          endpoint.broadcastDownloads += (await response.clone().json()).peers.length;
        }
      }
      if (
        response.ok &&
        req.method === "POST" &&
        req.url === "/v1/presence-bridge" &&
        JSON.parse(JSON.parse(body).packet).result
      )
        endpoint.presenceReplies++;
      if (response.ok && req.method === "POST" && req.url === "/v1/deposit")
        endpoint.trackHttpDeposit?.(JSON.parse(body).event.slice(0, 64));
      if (
        response.ok &&
        req.method === "POST" &&
        req.url === "/v1/deposit" &&
        endpoint.historyMailbox &&
        JSON.parse(body).mailbox === endpoint.historyMailbox
      ) {
        const wire = JSON.parse(body).event;
        endpoint.historyWires.push(wire);
        if (endpoint.historyWires.length === 1) {
          await response.arrayBuffer();
          res.destroy();
          return;
        }
      }
      res.writeHead(response.status, Object.fromEntries(response.headers));
      res.end(Buffer.from(await response.arrayBuffer()));
    } catch {
      res.writeHead(500);
      res.end();
    }
  });
  const { WebSocketServer } =
    await import("../../services/public-post-office/node_modules/ws/wrapper.mjs");
  const ws = new WebSocketServer({
    noServer: true,
    handleProtocols: (protocols) =>
      protocols.has("mt-mail-v2") ? "mt-mail-v2" : false,
  });
  const bridges = new Set();
  let nextSocket = 0;
  endpoint.disconnectBridges = () => {
    const count = bridges.size;
    for (const socket of bridges) socket.terminate();
    return count;
  };
  server.on("upgrade", async (req, socket, head) => {
    try {
      if (endpoint.blockUpgrade) return socket.destroy();
      const response = await endpoint.worker.dispatchFetch(
        "https://office.test" + req.url,
        { headers: req.headers },
      );
      if (!response.webSocket) return socket.destroy();
      ws.handleUpgrade(req, socket, head, (client) => {
        if (req.url === "/v1/wake") {
          bridges.add(client);
          client.once("close", () => bridges.delete(client));
        }
        const remote = response.webSocket;
        const connection = ++nextSocket;
        let pending;
        let dropReceipt;
        client.on("message", (data) => {
          const message = data.toString();
          if (message.startsWith("{")) {
            const frame = JSON.parse(message);
            pending = {
              id: frame.id,
              action: frame.action,
              mailbox: frame.body.mailbox,
              device: frame.body.device,
            };
            if (frame.action === "presence-bridge") {
              const packet = JSON.parse(frame.body.packet);
              if (packet.broadcast === 1) pending.broadcast = packet.peers.length;
            }
            if (
              frame.action === "presence-bridge" &&
              frame.body.packet === '{"discover":true}'
            )
              endpoint.inventoryReads++;
            if (frame.action === "read")
              endpoint.trackSocketRead?.(frame.body.after);
            if (frame.action === "deposit") {
              endpoint.trackDeposit?.(frame.body);
              if (endpoint.dropNextSocketReceipt) {
                endpoint.dropNextSocketReceipt = false;
                dropReceipt = frame.id;
              }
              endpoint.deposits++;
              endpoint.depositIds.push(frame.body.event.slice(0, 64));
            }
          }
          remote.send(message);
        });
        client.on("close", () => remote.close());
        client.on("error", () => client.terminate());
        remote.addEventListener("close", () => client.close());
        remote.addEventListener("message", ({ data }) => {
          if (data === "heartbeat-v1") endpoint.subscribed = true;
          if (
            pending &&
            typeof data === "string" &&
            data.startsWith("{")
          ) {
            const reply = JSON.parse(data);
            if (reply.id === pending.id) {
              if (reply.status === 200 && pending.action === "challenge")
                endpoint.socketProofs++;
              if (reply.status === 200 && pending.action === "presence")
                endpoint.trackPhonePresence?.(pending, reply.value?.peer);
              if (reply.status === 200 && pending.broadcast !== undefined) {
                endpoint.socketBroadcastUploads += pending.broadcast;
                endpoint.broadcastUploads += pending.broadcast;
                endpoint.broadcastDownloads += reply.value.peers.length;
              }
              endpoint.trackSocketReply?.({
                ...pending,
                connection,
                status: reply.status,
              });
              pending = undefined;
            }
            if (reply.id === dropReceipt && [200, 201].includes(reply.status)) {
              client.terminate();
              return;
            }
          }
          client.send(data);
        });
        remote.accept();
      });
    } catch {
      socket.destroy();
    }
  });
  const office = await listen(server);
  return Object.assign(endpoint, { office, key, secret });
}
async function verifyApplication(page, origin, grant, keys, tls, listen) {
  const nonce = "cd".repeat(32);
  let submitted = 0;
  const local = await listen(
    createServer(tls, async (req, res) => {
      const headers = {
        "access-control-allow-origin": origin,
        "access-control-allow-methods": "POST",
        "access-control-allow-headers": "content-type",
      };
      function reply(status, body) {
        res
          .writeHead(status, { ...headers, "content-type": "application/json" })
          .end(JSON.stringify(body));
      }
      if (req.method === "OPTIONS") return reply(204, {});
      const chunks = [];
      for await (const chunk of req) chunks.push(chunk);
      const body = JSON.parse(Buffer.concat(chunks));
      if (req.url === "/v1/identity")
        return reply(200, {
          signature: sign(
            null,
            Buffer.from("mesh-talk-public-office-identity-v1\n" + body.client),
            keys.privateKey,
          ).toString("hex"),
        });
      if (req.url === "/v1/challenge")
        return reply(body.apply ? 200 : 403, { nonce });
      assert.equal(req.url, "/v1/apply");
      const { account, device, mailbox, certificate } = grant;
      assert.deepEqual(
        [body.account, body.device, body.mailbox, body.certificate],
        [account, device, mailbox, certificate],
      );
      assert.ok(
        verify(
          null,
          Buffer.from(
            [
              "mesh-talk-public-office-v1",
              "apply",
              account,
              device,
              mailbox,
              nonce,
              "0",
            ].join("\n"),
          ),
          createPublicKey({
            key: Buffer.from("302a300506032b6570032100" + device, "hex"),
            format: "der",
            type: "spki",
          }),
          Buffer.from(body.signature, "hex"),
        ),
      );
      submitted++;
      reply(200, { pending: true });
    }),
  );
  // Resolve only this synthetic mDNS hostname to the isolated HTTPS server.
  await page.evaluate((local) => {
    const send = window.fetch;
    window.restoreOfficeFetch = () => {
      window.fetch = send;
      delete window.restoreOfficeFetch;
    };
    window.fetch = (input, init) => {
      const url = new URL(input, location.href);
      return send.call(
        window,
        url.origin === "https://desktop.local:8878"
          ? local + url.pathname
          : input,
        init,
      );
    };
  }, local);
  try {
    const setup = page.locator(".office-root details");
    await setup.locator("summary").click();
    await capturePhone(page, "lan-office-certificate");
    assert.equal(
      await setup.locator("a").getAttribute("download"),
      "Mesh-Talk-desktop.local.cer",
    );
    await setup.locator("button").click();
    await page
      .locator("#office-status")
      .filter({ hasText: /Access requested/ })
      .waitFor();
    assert.equal(submitted, 1);
    assert.ok(await page.locator("#deposit").isHidden());
    await setup.locator("summary").click();
    console.log(
      "Passed LAN certificate guidance, signed application and pending access isolation.",
    );
  } finally {
    await page.evaluate(() => window.restoreOfficeFetch());
  }
}

export async function verifyOffice(page, origin, tls, listen, native) {
  await page.locator("#compose:visible").waitFor();
  await openChatConnections(page);
  const access = page.locator("#sync-access");
  const bounds = await access.boundingBox();
  assert.ok(
    bounds &&
      bounds.y >= 0 &&
      bounds.y + bounds.height <= page.viewportSize().height,
  );
  await access.click();
  await page.locator("#copy-grant").waitFor();
  assert.ok(await page.locator("#office-url").isHidden());
  const shortcutGrant = JSON.parse(
    await page.locator("#grant-data").inputValue(),
  );
  await access.click();
  assert.equal(await page.locator("#grant-data").inputValue(), "");
  await page.locator("#office-settings > summary").click();
  await capturePhone(page, "suggested");
  assert.ok(await page.locator("#deposit").isHidden());
  await page.locator("#manual-office > summary").click();
  await page.locator("#office-url").waitFor();
  await capturePhone(page, "office-form");
  await page.getByText("Show mailbox grant details", { exact: true }).click();
  await page.waitForFunction(
    () => document.getElementById("grant-data").value.length > 0,
  );
  const grant = JSON.parse(await page.locator("#grant-data").inputValue());
  await capturePhone(page, "grant");
  await checkRuntime("MT-PWA-020", "browser_runtime", async () => {
    await page.locator("#grant-info").click();
    assert.equal(await page.locator("#grant-data").inputValue(), "");
  });
  await page.locator("#history-grant").click();
  await page.waitForFunction(
    () => document.getElementById("grant-data").value.length > 0,
  );
  const historyAccess = JSON.parse(
    await page.locator("#grant-data").inputValue(),
  );
  assert.deepEqual(shortcutGrant, historyAccess);
  assert.deepEqual({ ...historyAccess, mailbox: grant.mailbox }, grant);
  await page.locator("#history-grant").click();
  assert.equal(await page.locator("#grant-data").inputValue(), "");
  const { office, key, secret } = native.endpoint;
  assert.equal(
    native.endpoint.unverifiedRequests,
    0,
    "an unverified suggestion must never receive credentials or mail",
  );
  const admin = "Bearer " + randomUUID();
  const root = resolve("services/public-post-office");
  const source = await officeModules();
  const dir = await mkdtemp(join(tmpdir(), "mesh-mail-custody-"));
  const start = () =>
    startOfficeRuntime({
      source,
      resourcePersistencePath: dir,
      bindings: {
        ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
        ACCOUNT_KEYS: grant.account,
        PWA_ORIGIN: "https://primary.example.org," + origin,
        NODE_SIGNING_PKCS8: secret,
      },
    });
  let worker = (native.endpoint.worker = start());
  try {
    // Simulate an unreadable endpoint without sending any grant material.
    const unavailable = await listen(
      createServer(tls, (req, res) => req.socket.destroy()),
    );
    await page.locator("#office-url").fill(unavailable);
    await page.locator("#office-key").fill(key);
    await page
      .getByText("Verify and save post office", { exact: true })
      .click();
    await page.locator("#office-guide a").waitFor();
    await capturePhone(page, "office-error");
    assert.equal(
      await page.locator("#office-guide a").getAttribute("href"),
      unavailable + "/",
    );
    const certificateHelp = page.locator("#office-guide details > summary");
    assert.equal(
      await certificateHelp.evaluate(el => getComputedStyle(el, "::before").content),
      "none",
      "Certificate help must not inherit the add-office toggle",
    );
    await certificateHelp.click();
    await page.locator("#office-guide select").waitFor();
    await page.locator("#manual-office > summary").click();
    assert.ok(await page.locator("#office-url").isHidden());
    await verifyApplication(
      page,
      origin,
      grant,
      native.endpoint.lanKeys,
      tls,
      listen,
    );
    const suggestion = page.locator("#office-options > button").first();
    assert.equal(
      await suggestion.innerText(),
      "Connect · " + new URL(office).host,
    );
    const attempts = Number(process.env.PWA_TEST_DENIAL_ROUNDS ?? 1);
    assert.ok(Number.isInteger(attempts) && attempts >= 1 && attempts <= 50);
    await checkRuntime("MT-PWA-019", "backend_runtime", async () => {
      for (let attempt = 1; attempt <= attempts; attempt++) {
        // Distinguish a missing or unexpected mailbox response from a UI failure.
        const [denial] = await Promise.all([
          page.waitForResponse(
            (response) =>
              response.url() === office + "/v1/challenge" &&
              response.request().method() === "POST",
          ),
          suggestion.click(),
        ]);
        assert.equal(
          denial.status(),
          403,
          "Unapproved mailbox must deny the challenge",
        );
        // The click clears the previous result synchronously and disables the
        // control until its own request has finished updating the UI.
        await page
          .locator("#office-options > button:first-of-type:enabled")
          .waitFor();
        await page
          .locator("#office-status")
          .filter({ hasText: /mailbox access.*403/ })
          .waitFor();
        assert.ok(await page.locator("#office-guide").isHidden());
      }
    });
    console.log("Verified HTTP and visible mailbox denials", attempts);
    await capturePhone(page, "office-denied");
    const { stdout } = await promisify(execFile)(process.execPath, [
      join(root, "office-cli.mjs"),
      "keygen",
      join(dir, "bridge-key"),
    ]);
    const bridgeGrant = {
      account: grant.account,
      mailbox: grant.mailbox,
      device: stdout.trim(),
      role: "bridge",
      acceptPaired: true,
    };
    const enroll = await worker.dispatchFetch("https://office.test/v1/grant", {
      method: "POST",
      headers: { Authorization: admin },
      body: JSON.stringify(bridgeGrant),
    });
    assert.equal(enroll.status, 200);
    const historyGrant = { ...bridgeGrant, mailbox: historyAccess.mailbox };
    assert.notEqual(historyGrant.mailbox, grant.mailbox);
    if (process.env.PWA_TEST_NATIVE_OFFICE === "1") {
      const approved = await worker.dispatchFetch(
        "https://office.test/v1/grant",
        {
          method: "POST",
          headers: { Authorization: admin },
          body: JSON.stringify(historyGrant),
        },
      );
      assert.equal(approved.status, 200);
      native.endpoint.historyMailbox = historyGrant.mailbox;
      native.endpoint.historyWires = [];
      native.endpoint.dropHistoryUploads =
        process.env.PWA_TEST_GATEWAY_OUTAGE === "http-only";
    }
    // A synthetic .local name must never escape onto the test machine's LAN.
    await page.evaluate(() => {
      const send = window.fetch;
      window.restoreSetup = () => {
        window.fetch = send;
        delete window.restoreSetup;
      };
      window.fetch = (input, ...args) =>
        String(input).startsWith("https://desktop.local:8878/")
          ? Promise.reject(new TypeError("Offline"))
          : send.call(window, input, ...args);
    });
    await page.locator("#verify-all").click();
    await page.locator("#verify-all:enabled").waitFor();
    await page.evaluate(() => window.restoreSetup());
    await checkRuntime("MT-PWA-019", "browser_runtime", async () => {
      assert.match(
        await page.locator("#setup-result").innerText(),
        /Verified 1.*desktop.local/,
      );
      assert.equal(
        await page.locator("#route-status").innerText(),
        "Automatic · My computer",
      );
    });
    await capturePhone(page, "partial-setup");
    await page.evaluate(async () => {
      const { orderedOffices, addressScope } = await import("./routes.js");
      const lan = { key: "lan", url: "https://desktop.local:8878" };
      const remote = { key: "public", url: "https://example.workers.dev" };
      const full = Array.from({ length: 8 }, (_, i) => ({
        key: "public-" + i,
        url: "https://8.8.8." + (i + 1),
      }));
      const nearby = Array.from({ length: 8 }, (_, i) => ({
        key: "local-" + i,
        url: "https://office" + i + ".local",
      }));
      const combined = orderedOffices([...full, ...nearby, ...full]);
      if (
        combined.length !== 16 ||
        combined[0] !== nearby[0] ||
        orderedOffices(combined, full[7])[0] !== full[7]
      ) throw Error("A full public list displaced the LAN directory");
      const late = { key: "later", url: "https://example.hostless.app" };
      if (addressScope(late.url) !== "public" ||
          addressScope(late.url + ".invalid") !== "unknown" ||
          !orderedOffices([...combined, late]).includes(late))
        throw Error("Saved office was lost or misclassified");
      const offices = orderedOffices([remote, lan, lan]);
      const preferred = orderedOffices(offices, remote);
      const saved = JSON.parse(
        JSON.stringify({ backups: preferred, backup: preferred[0] }),
      );
      if (
        offices.length !== 2 ||
        offices[0] !== lan ||
        orderedOffices(saved.backups, saved.backup)[0].key !== remote.key
      )
        throw Error("Backup order changed");
    });
    await page.evaluate(checkOfficeHealth);
    await verifyOfficeControls(page, office);
    await returnToOfficeChat(page);
    console.log(
      "Passed paired office setup without entering an office address or signing key.",
    );
    if (native.endpoint.historyWires) {
      // Observe commit order without delaying either request. The history
      // checkpoint must follow the recipient custody transaction, even when
      // the first upload response is lost and a reload interrupts recovery.
      const observeCustody = (office) => {
        if (sessionStorage.getItem("observe-custody") !== office) return;
        sessionStorage.removeItem("observe-custody");
        const put = IDBObjectStore.prototype.put;
        let committed = false;
        IDBObjectStore.prototype.put = function (row, ...args) {
          if (this.name === "outbox" && row.officeKey === office &&
              row.custody?.office === office && row.custody.receipt.signature && !row.officeSet)
            this.transaction.addEventListener("complete", () => { committed = true; });
          if (this.name === "sessions" && String(args[0]).startsWith("history/")) {
            window.custodyBeforeHistory = committed;
            IDBObjectStore.prototype.put = put;
          }
          return put.call(this, row, ...args);
        };
      };
      await page.evaluate(office => sessionStorage.setItem("observe-custody", office), key);
      if (native.endpoint.dropHistoryUploads)
        await page.evaluate(observeCustody, key);
      else await page.addInitScript(observeCustody, key);
    }
    if (
      process.env.PWA_TEST_GATEWAY_OUTAGE === "http-only" &&
      process.env.PWA_TEST_NATIVE_OFFICE === "1"
    ) {
      const queued = await page.evaluate(async () => {
        const { deliverPending, localPreference, queueText } =
          await import("./outbox.js");
        const peer = await localPreference("last-recipient");
        const key = "route/" + peer.account + "/" + peer.device;
        const route = await localPreference(key);
        await localPreference(key, { ...route, office: route.backup });
        await queueText(
          peer,
          "Offline custody via public office",
          route.backup,
        );
        return deliverPending(route.backup, peer);
      });
      assert.equal(queued, 1);
      assert.equal(await page.evaluate(() => window.custodyBeforeHistory), true);
      await page.reload();
      await page.locator("#compose:visible").waitFor();
    } else {
      // Stop at the submission boundary after the enqueue commit. A live
      // office socket can bypass the desktop HTTP challenge entirely. The
      // first HTTP challenge may already be for sibling history after custody.
      await page.evaluate(() => {
        const request = navigator.locks.request.bind(navigator.locks);
        navigator.locks.request = (name, ...args) => {
          if (
            name === "mesh-talk-pwa/submission" &&
            document.querySelector("#send").hasAttribute("aria-busy") &&
            document.querySelector("#reply-list li.own:last-child button")
              ?.textContent === "Offline custody via public office"
          ) {
            window.selectingRoute = true;
            return new Promise(() => {});
          }
          return request(name, ...args);
        };
      });
      await page
        .locator("#message-text")
        .fill("Offline custody via public office");
      await page.getByRole("button", { name: "Send", exact: true }).click();
      await page.waitForFunction(() => window.selectingRoute);
      await page
        .getByText("Offline custody via public office", { exact: true })
        .waitFor();
      assert.ok(await page.evaluate(async () => {
        const { borrowDatabase, releaseDatabase } = await import("./device.js");
        const { result } = await import("./message-storage.js");
        const db = await borrowDatabase();
        try {
          const rows = await result(db.transaction("outbox").objectStore("outbox").getAll());
          return rows.length === 1 && !rows[0].custody;
        } finally {
          releaseDatabase(db);
        }
      }), "The first submission must still be pending before reload");
      await page.reload();
      console.log("Restarted after durable enqueue before submission.");
    }

    await page
      .locator('#reply-list li.own[data-delivery="held"]')
      .filter({ hasText: "Held by post office" })
      .last()
      .waitFor();
    if (native.endpoint.historyWires && !native.endpoint.dropHistoryUploads) {
      // Held now precedes the sibling upload. Let the first submission lose
      // its history response before restarting the worker and the client.
      await page.evaluate(() =>
        navigator.locks.request("mesh-talk-pwa/submission", () => {}),
      );
      assert.equal(await page.evaluate(() => window.custodyBeforeHistory), true,
        "Recipient custody must be durable before the first history checkpoint");
      assert.equal(native.endpoint.historyWires.length, 1,
        "The original history submission must reach the office before restart");
    }
    await openChatConnections(page);
    await worker.dispose();
    worker = native.endpoint.worker = start();
    await page.reload();
    await page.locator("#compose:visible").waitFor();
    await openChatConnections(page);
    await page.locator("#office-settings > summary").click();
    await checkRuntime("MT-PWA-022", "browser_runtime", async () => {
      await page.locator("#manual-transfer > summary").waitFor();
      assert.ok(await page.locator("#pull-mail").isHidden());
      await openManualTransfer(page);
      await page.getByText("Check post-office replies", { exact: true }).click();
      await page.getByText("Post-office check complete.").waitFor();
      await capturePhone(page, "pull");
      await page.getByText("Deposit pending messages", { exact: true }).click();
      await page
        .getByText("Post office confirmed custody of 1 message(s).")
        .waitFor();
    });
    if (native.endpoint.historyWires) {
      await checkRuntime("MT-PWA-022", "backend_runtime", async () => {
        if (native.endpoint.dropHistoryUploads) {
          native.endpoint.dropHistoryUploads = false;
          native.endpoint.beforeReceipt = native.endpoint.historyWires.length;
          assert.ok(native.endpoint.beforeReceipt >= 2);
        } else assert.equal(native.endpoint.historyWires.length, 2);
        assert.ok(
          native.endpoint.historyWires[0] === native.endpoint.historyWires[1],
          "Lost history response must retry identical ciphertext after reload",
        );
      });
    }
    await capturePhone(page, "deposit");
    if (process.env.PWA_TEST_NATIVE_OFFICE === "1") {
      const { verifyNativeOffice } =
        await import("./pwa-native-office-fixture.mjs");
      await verifyNativeOffice({
        page,
        origin,
        tls,
        listen,
        grant,
        dir,
        office,
        key,
        bridgeGrant,
        historyGrant,
        ...native,
      });
    }
  } finally {
    await worker.dispose();
    await rm(dir, { recursive: true, force: true });
  }
}

// Closing a dialog schedules a separate history traversal. A hidden sheet
// alone doesn't mean reload will restore the conversation underneath it.
async function returnToOfficeChat(page) {
  await page.locator("#close").click();
  await page.locator("#details").waitFor({ state: "hidden" });
  await page.waitForFunction(
    () => history.state?.view === "chat" && !history.state.sheet,
  );
  await page.locator("#compose:visible").waitFor();
}

// Use the paired installation and an isolated, never-contacted second route.
// A refresh must not let discovery, another chat or an old preference bypass
// a device choice. The approved live office is restored before the send rig.
export async function checkOfficeHealth() {
  const { routePanel, submissionRoutes } = await import("./routes.js");
  const primary = { key: "primary" }, disabled = { key: "paused" }, backup = { key: "backup" };
  const candidates = submissionRoutes(primary, [disabled, backup],
    office => office !== disabled, office => office === primary ? 5000 : 0, () => true);
  if (candidates.length !== 2 || candidates[0] !== backup || candidates[1] !== primary)
    throw Error("A ready but disabled office displaced an approved route");
  const { ConnectionProblem } = await import("./connection.js");
  const list = document.getElementById("nodes");
  const bar = document.getElementById("forwarding");
  const saved = [...list.querySelector("ul").childNodes];
  const hidden = [list.hidden, bar.hidden];
  try {
    const office = { key: "test", url: "https://test.workers.dev", presence: true };
    const panel = routePanel(en => en);
    const binding = { gateway: "https://desktop.local" };
    panel.configure(binding, undefined, undefined, undefined, [office]);
    const status = list.querySelector("li:last-child small");
    const expect = state => {
      if (status.dataset.state !== state) throw Error("Unexpected route state " + status.dataset.state);
    };
    const fail = code => panel.watch(office, async () => {
      throw new ConnectionProblem(office.url, code);
    }).catch(() => {});
    panel.live(office, false);
    expect("disconnected");
    await fail(0);
    expect("failed");
    panel.live(office, true, 20);
    expect("degraded");
    if (!status.textContent.includes("Connected")) throw Error("Recovered heartbeat hidden");
    await fail(403);
    panel.live(office, true, 24);
    expect("denied");
    await fail(429);
    expect("limited");
    await panel.watch(office, async () => 1);
    expect("reachable");
    panel.configure(binding, undefined, undefined, undefined, [], [], [office]);
    panel.live(office, true);
    expect("disabled");
  } finally {
    list.querySelector("ul").replaceChildren(...saved);
    [list.hidden, bar.hidden] = hidden;
  }
}

async function verifyOfficeControls(page, office) {
  const row = (host) => page.locator("#nodes li").filter({ hasText: host });
  const host = new URL(office).host;
  const live = row(host);
  const manage = (node) => node.locator("[data-manage-office]").click();
  const settled = async () => {
    await page.locator("#office-manager").waitFor({ state: "hidden" });
    await page.waitForFunction(
      () => history.state?.view === "details" && !history.state.sheet,
    );
    await page.locator("#connections").waitFor();
  };
  const recipient = () => page.evaluate(async () => {
    const { localPreference } = await import("./message-storage.js");
    const peer = await localPreference("last-recipient");
    if (!peer?.account || !peer.device) throw Error("No saved chat for office restart");
    return peer.account + "/" + peer.device;
  });
  const original = await recipient();
  const reload = async () => {
    assert.ok((await recipient()) === original, "Office setup changed the saved chat");
    await page.reload();
    try {
      await page.locator("#compose:visible").waitFor();
    } catch (cause) {
      const stage = await page.evaluate(() => {
        const visible = ["launch", "link", "choose", "chat", "details", "office-manager"]
          .filter(id => document.getElementById(id)?.getClientRects().length);
        return JSON.stringify({
          visible,
          ready: performance.getEntriesByName("chat-ready").length > 0,
          chat: history.state?.view === "chat",
          sheet: !!history.state?.sheet,
        });
      }).catch(() => "document unavailable");
      throw Error("Office restart did not restore the composer " + stage, { cause });
    }
    assert.ok((await recipient()) === original, "Office restart changed the saved chat");
    await openChatConnections(page);
  };
  await manage(live);
  await capturePhone(page, "office-managed");
  await page.locator("#managed-toggle").click();
  await settled();
  await live.locator('[data-state="disabled"]').waitFor();
  await returnToOfficeChat(page);
  const legacy = await page.evaluate(async () => {
    const {localPreference} = await import("./message-storage.js");
    const {savedBinding} = await import("./device.js");
    const {accountOfficeKey} = await import("./directory.js");
    const {retiredOffice} = await import("./install.js");
    const {hex} = await import("./wire.js");
    const list = await localPreference("office-list") ?? [];
    const binding = await savedBinding();
    const {certificate} = binding;
    const account = accountOfficeKey(binding);
    const notices = "device-notices/" + hex(certificate.device_ed25519_pub) +
      "/" + hex(certificate.account_ed25519_pub);
    const old = {
      url: "https://mesh-talk-public-post-office-dev.kingson4wu.workers.dev",
      key: "90c0c348b985bf89fc6a4162814631b0d108b410243b6513756dfcaae855c48e",
    };
    if (!list.length || !retiredOffice(old) || retiredOffice({...old,key:list[0].key}) ||
        retiredOffice({...old,url:list[0].url})) throw Error("Wrong retirement scope");
    const extra = {key:"aa".repeat(32),url:"https://discard.invalid"};
    await localPreference("office-list",[...list,extra,old]);
    await localPreference(account,[...(await localPreference(account) ?? []), old]);
    await localPreference("post-office",old);
    await localPreference("route/fixture/device",{office:extra,backup:extra,backups:[extra,list[0],old]});
    await localPreference(notices,{
      active:{provider:old.key+"/"+old.url,muted:["fixture"],tokens:{}},showSender:true,
    });
    return {key:old.key,notices,account};
  });
  await reload();
  await page.evaluate(async ({key,notices,account}) => {
    const {localPreference} = await import("./message-storage.js");
    for (const name of ["office-list", account, "post-office", "route/fixture/device"]) {
      if (JSON.stringify(await localPreference(name)).includes(key))
        throw Error("Retired fixture survived in " + name.split("/")[0]);
    }
    const preferences = await localPreference(notices);
    if (preferences.active || preferences.pending || !preferences.showSender ||
        preferences.muted?.[0] !== "fixture") throw Error("Unexpected notification migration");
  }, legacy);
  await live.locator('[data-state="disabled"]').waitFor();
  assert.equal(await page.locator("#office-options > button").filter({hasText:host}).count(),0);
  const other = row("discard.invalid");
  await manage(other);
  await page.locator("#managed-delete").click();
  await capturePhone(page, "office-delete");
  await page.locator("#managed-cancel").click();
  await settled();
  assert.equal(await other.count(),1);
  await manage(other);
  await page.locator("#managed-delete").click();
  await page.locator("#managed-delete[data-confirm]").click();
  await settled();
  await other.waitFor({state:"detached"});
  await manage(live);
  await page.locator("#managed-toggle").click();
  await settled();
  await returnToOfficeChat(page);
  await reload();
  await live.locator("[data-manage-office]").waitFor();
  assert.equal(await live.locator('[data-state="disabled"]').count(),0);
  assert.equal(await other.count(),0);
  await page.evaluate(async () => {
    const {localPreference} = await import("./message-storage.js");
    const {readRestrictions} = await import("./office-access.js");
    const choice=await localPreference("route/fixture/device");
    if (choice.office || choice.backups.length!==1 || choice.backup?.key!==choice.backups[0].key ||
        (await localPreference("office-list")).some(o=>o.url.includes("discard.invalid")) ||
        !(await readRestrictions()).some(o=>o.key==="aa".repeat(32)&&!o.url))
      throw Error("The deleted office survived in local preferences");
  });
  console.log("Passed office pause, restart, cancellation, removal, cross-chat cleanup and resume.");
}

// Use dedicated keys and intercept both synthetic origins before any network
// access. Exercise installation settings before selecting a conversation.
export async function verifyOfficeEntry(page) {
  const local = "https://entry.local:8878", remote = "https://entry.example.org";
  // WebKit can dispatch preflights outside Playwright's route interceptor.
  // Stub only the two fixture identities and verify real signed challenges.
  const key = await page.evaluate(async ({local, remote}) => {
    const keys = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
    const hex = data => [...new Uint8Array(data)].map(n => n.toString(16).padStart(2, "0")).join("");
    const send = window.fetch;
    window.restoreOfficeFetch = () => {
      window.fetch = send;
      delete window.restoreOfficeFetch;
      delete window.acceptAlternate;
      delete window.officeProbes;
      delete window.officeProbeCancelled;
    };
    let mismatch = true;
    window.officeProbes = 0;
    window.acceptAlternate = () => { mismatch = false; };
    window.fetch = async (input, init) => {
      const url = String(input);
      if (url === remote + "/v1/challenge") {
        window.officeProbes++;
        if (window.officeProbes === 1) return new Response(null, {status: 403});
        if (window.officeProbes === 2) return Response.json({nonce:"ab".repeat(32), accountAccess:true});
        return new Promise((_, reject) => init.signal.addEventListener("abort", () => {
          window.officeProbeCancelled = true;
          reject(init.signal.reason);
        }, {once:true}));
      }
      if (url === remote + "/v1/read") {
        const {signature} = JSON.parse(init.body);
        if (!/^[a-f0-9]{128}$/.test(signature)) throw Error("Unsigned read");
        return Response.json({items:[], more:false});
      }
      if (url !== local + "/v1/identity" && url !== remote + "/v1/identity")
        return send(input, init);
      const {client} = JSON.parse(init.body);
      const nonce = mismatch && url.startsWith(remote) ? "wrong" : client;
      const message = new TextEncoder().encode("mesh-talk-public-office-identity-v1\n" + nonce);
      const signature = hex(await crypto.subtle.sign("Ed25519", keys.privateKey, message));
      return Response.json({accountAccess: true, signature});
    };
    return hex(await crypto.subtle.exportKey("raw", keys.publicKey));
  }, {local, remote});
  const entries = () => page.evaluate(async key => {
    const {localPreference} = await import("./message-storage.js");
    return (await localPreference("office-list")).filter(o => o.key === key);
  }, key);
  const row = page.locator("#nodes li").filter({hasText: "entry.local:8878"});
  const manage = () => row.locator("[data-manage-office]").click();
  const settled = () => page.waitForFunction(() => !document.querySelector("#office-manager").open &&
    history.state?.view === "details" && !history.state.sheet);
  try {
    const add = page.locator("#manual-office > summary");
    assert.ok(await add.isVisible(), "Global connection settings must offer Add post office");
    await add.click();
    for (const id of ["grant-info","history-grant","deposit","pull-mail","sync-access"])
      assert.ok(await page.locator("#"+id).isHidden());
    const draft = await page.evaluate(async ({local, key}) => {
      const {officeInvitation} = await import("./office-setup.js");
      const invite = address => ["mesh-talk-office-v1", address, key].join("\n");
      for (const address of ["http://example.org", "https://a:b@example.org", local + "/path", local + "?secret", local + "#token"])
        if (officeInvitation(invite(address))) throw Error("Accepted non-origin invite");
      if (officeInvitation(invite(local) + "\nextra")) throw Error("Unexpected invite data");
      return officeInvitation(invite(local));
    }, {local, key});
    assert.deepEqual(draft, {url: local, key});
    await page.locator("#office-url").fill(draft.url);
    await page.locator("#office-key").fill(draft.key);
    await page.locator("#office-form button").click();
    await row.waitFor();
    await page.locator("#manage-saved").click();
    await page.locator("#managed-join").waitFor();
    await page.locator("#managed-cancel").click();
    await add.click();
    await manage();
    await page.locator("#managed-alternate summary").click();
    await page.locator("#alternate-url").fill(remote);
    const save = page.locator("#alternate-form button");
    await save.click();
    await page.locator("#managed-error").waitFor();
    assert.deepEqual(await entries(), [{url: local, key}]);
    await page.evaluate(() => window.acceptAlternate());
    await save.click();
    await settled();
    assert.deepEqual(await entries(), [{url: local, key, alternate: remote}]);
    assert.equal(await page.evaluate(() => window.officeProbes), 0);
    await page.locator("#away-address").selectOption({label:"entry.example.org"});
    await page.locator("#away-check").click();
    await page.locator("#away-result").filter({hasText:"Ask the operator"}).waitFor();
    assert.equal(await page.evaluate(() => window.officeProbes), 1);
    await page.locator("#away-check").click();
    await page.locator("#away-result").filter({hasText:"Identity and account read verified"}).waitFor();
    await page.locator("#away-check").click();
    await page.waitForFunction(() => window.officeProbes === 3);
    await page.locator("#away-address").dispatchEvent("change");
    await page.waitForFunction(() => window.officeProbeCancelled);
    assert.equal(await page.locator("#away-result").textContent(), "");
    assert.deepEqual(await entries(), [{url: local, key, alternate: remote}]);
    await manage();
    await page.locator("#managed-label > summary").click();
    await page.locator("#office-label").fill("Home office");
    await page.locator("#label-form button").click();
    await settled();
    assert.equal((await entries())[0].label, "Home office");
    await row.getByText(/Home office/).waitFor();
    assert.equal(await row.count(), 1);
    await manage();
    assert.match(await page.locator("#managed-host").innerText(), /entry\.example\.org/);
    await page.locator("#managed-toggle").click();
    await settled();
    await row.locator('[data-state="disabled"]').waitFor();
    await manage();
    assert.ok(await page.locator("#managed-alternate").isHidden());
    await page.locator("#managed-toggle").click();
    await settled();
    await manage();
    assert.match(await page.locator("#managed-host").innerText(), /entry\.example\.org/);
    await page.locator("#managed-delete").click();
    await page.locator("#managed-delete[data-confirm]").click();
    await settled();
    assert.deepEqual(await entries(), []);
    assert.equal(await row.count(), 0);
    console.log("Passed global office add, wrong-key rejection, alias, pause, resume and removal.");
  } finally {
    await page.evaluate(() => window.restoreOfficeFetch());
  }
}
