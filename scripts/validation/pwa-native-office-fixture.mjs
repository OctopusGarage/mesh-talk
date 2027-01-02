import { checkRuntime } from "../evals/pwa-runtime.mjs";
import { capturePhone, openChatConnections, openManualTransfer } from "./pwa-capture.mjs";
import assert from "node:assert/strict";
import { spawn, execFile } from "node:child_process";
import { promisify } from "node:util";
import { createSocket } from "node:dgram";
import { createServer as tlsServer } from "node:https";
import { createServer } from "node:net";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { join, resolve } from "node:path";
import { readFile, writeFile } from "node:fs/promises";
import { setTimeout as delay } from "node:timers/promises";

import { checks } from "../../services/public-post-office/node-office-verifier.mjs";
import { phoneProfiles, waitForCommit } from "./pwa-phone-pair.mjs";
const run = promisify(execFile);

export function remainingSetupWindow(setupEnd, now) {
  const window = checks.challengeWindowMs;
  return Math.floor(setupEnd / window) === Math.floor(now / window)
    ? window - (now % window)
    : 0;
}

async function checkRepliesUntil(page, matches, advance) {
  const deadline = Date.now() + 90000;
  while (!(await matches())) {
    assert.ok(
      Date.now() < deadline,
      "Expected mail through the selected office",
    );
    if (advance) await advance();
    await openManualTransfer(page);
    await page.getByText("Check post-office replies", { exact: true }).click();
    await page.waitForFunction(
      () => !document.getElementById("pull-mail").disabled,
    );
    assert.equal(
      await page.locator("#office-status").innerText(),
      "Post-office check complete.",
    );
    if (!(await matches())) await new Promise((done) => setTimeout(done, 1000));
  }
}

export function forwardNativeOfficeRequest(base, req, body) {
  // The native hop owns its Host and body framing. Forward the JSON and
  // browser policy headers without duplicating fetch's Content-Length.
  const headers = new Headers();
  for (const name of [
    "content-type",
    "origin",
    "access-control-request-method",
    "access-control-request-headers",
    "access-control-request-private-network",
  ]) {
    if (req.headers[name] !== undefined) headers.set(name, req.headers[name]);
  }
  return fetch(base + req.url, {
    method: req.method,
    headers,
    ...(body.length ? { body } : {}),
  });
}

export async function verifyNativeOffice({
  endpoint,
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
  peer,
  peerLines,
  restoreGateway,
  verifySwitch,
  forwardUpgrade,
  readMatch,
  account,
  cert,
}) {
  const cli = join(import.meta.dirname, "pwa-bridge-fixture.mjs"),
    configFile = join(dir, "bridge.json");
  const grants = join(dir, "grants.json");
  const live = process.env.PWA_LIVE_OFFICE_OPERATOR
    ? await (
        await import("../../services/public-post-office/live-check.mjs")
      ).prepareLive(
        process.env.PWA_LIVE_OFFICE_URL,
        process.env.PWA_LIVE_OFFICE_OPERATOR,
      )
    : undefined;
  const phones = await phoneProfiles(page.context().browser(), origin);
  const crossing = await phoneProfiles(page.context().browser(), origin);
  await writeFile(
    grants,
    JSON.stringify([
      bridgeGrant,
      historyGrant,
      ...phones.grants.map(({ account }) => ({ role: "account", account })),
      ...crossing.grants,
      ...(live ? [live.grant] : []),
    ]),
  );
  const listener = createServer().listen(0, "127.0.0.1");
  await once(listener, "listening");
  const http = listener.address().port;
  await new Promise((resolve) => listener.close(resolve));
  const socket = createSocket("udp4").bind(0, "127.0.0.1");
  await once(socket, "listening");
  const udp = socket.address().port;
  socket.close();
  const relay = spawn(
    resolve(process.env.MESH_TALK_NODE || "target/debug/mesh-talk-node"),
    [
      "--name",
      "Mailbox",
      "--keystore",
      join(dir, "relay/device"),
      "--password",
      "temporary",
      "--post-office",
      "--bridge",
      "--port",
      "0",
      "--discovery-port",
      String(udp),
      "--office-http-port",
      String(http),
      "--office-http-grants",
      grants,
      "--pwa-origin",
      "https://primary.example.org," + origin,
    ],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  const exit = once(relay, "exit");
  // A healthy socket can carry every renewal. Match the same phone and
  // conversation on both transports and require the browser to show it live.
  let peerUntil = 0;
  const observePresence = (scope, entry) => {
    if (
      scope.device === grant.device &&
      scope.mailbox === grant.mailbox &&
      entry?.announce?.name === "Recipient" &&
      Number.isSafeInteger(entry.expires_at_secs) &&
      entry.expires_at_secs > Date.now() / 1000
    )
      peerUntil = entry.expires_at_secs * 1000;
  };
  const observeHTTP = async (response) => {
    if (
      response.url() !== office + "/v1/presence" ||
      response.request().method() !== "POST" ||
      response.status() !== 200
    )
      return;
    const value = await response.json().catch(() => null);
    if (value?.peer)
      observePresence(response.request().postDataJSON(), value.peer);
  };
  try {
    const lines = createInterface({ input: relay.stdout })[
      Symbol.asyncIterator
    ]();
    const id = await readMatch(lines, /post-office ([0-9a-f]{32}) listening/);
    peer.stdin.write("/probe 127.0.0.1:" + udp + "\n");
    const poll = setInterval(() => peer.stdin.write("/peers\n"), 300);
    try {
      await readMatch(peerLines, new RegExp("peer (" + id + ") Mailbox"));
    } finally {
      clearInterval(poll);
    }
    const url = "http://127.0.0.1:" + http;
    const identity = await (
      await fetch(url + "/v1/identity", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ client: "01".repeat(32) }),
      })
    ).json();
    const denied = await fetch(url + "/v1/challenge", {
      method: "POST",
      headers: { "Content-Type": "application/json", Origin: origin },
      body: JSON.stringify({ ...grant, certificate: "00".repeat(64) }),
    });
    assert.equal(denied.status, 403);
    let phoneWatch = false,
      localSocketUnavailable = false;
    let rejectPresence = true,
      loseDeposit = false,
      spentDeposit = false,
      lostRequest;
    let stallAfterCommit = false, stalledAt, fallbackMs;
    let lostReplays = 0;
    const localServer = tlsServer(tls, async (req, res) => {
      const chunks = [];
      try {
        for await (const b of req) chunks.push(b);
        const body = Buffer.concat(chunks);
        if (
          req.url === "/v1/watch" &&
          req.method === "POST" &&
          JSON.parse(body).device === grant.device
        )
          phoneWatch = true;
        if (rejectPresence && req.url === "/v1/presence") {
          rejectPresence = false;
          res.writeHead(503).end();
          return;
        }
        // Chromium can repeat a POST on a stale pooled connection, even
        // though fetch was called once. Keep that exact request disconnected
        // so the browser sees the simulated outage, not a spent proof (403).
        if (req.url === "/v1/deposit" && lostRequest?.equals(body)) {
          lostReplays++;
          res.destroy();
          return;
        }
        const reply = await forwardNativeOfficeRequest(url, req, body);
        if (
          (loseDeposit || spentDeposit) &&
          req.method === "POST" &&
          req.url === "/v1/deposit" &&
          JSON.parse(body).mailbox === grant.mailbox &&
          reply.ok
        ) {
          if (spentDeposit) {
            spentDeposit = false;
            await reply.arrayBuffer();
            res.writeHead(403, {
              "Access-Control-Allow-Origin": origin,
              "Content-Type": "application/json",
            }).end("{}");
            return;
          }
          loseDeposit = false;
          lostRequest = body;
          await reply.arrayBuffer();
          // A network switch can leave the old TCP connection half open.
          // The old office has custody but the browser gets no response.
          if (stallAfterCommit) {
            stalledAt = performance.now();
            return;
          }
          res.destroy();
          return;
        }
        res.writeHead(reply.status, Object.fromEntries(reply.headers));
        res.end(Buffer.from(await reply.arrayBuffer()));
      } catch {
        res.writeHead(502);
        res.end();
      }
    });
    let sockets = 0;
    const localSockets = new Set();
    if (!process.env.PWA_TEST_WATCH)
      forwardUpgrade(
        localServer,
        () => (localSocketUnavailable ? undefined : http),
        (socket) => {
          sockets++;
          localSockets.add(socket);
          socket.once("close", () => localSockets.delete(socket));
        },
      );
    const local = await listen(localServer);
    await writeFile(
      configFile,
      JSON.stringify({
        presence: true,
        keyFile: "bridge-key",
        cursorFile: "cursor.json",
        account: grant.account,
        mailbox: grant.mailbox,
        local: { url: local, key: identity.publicKey },
        remote: { url: office, key },
      }),
    );
    // Match the deployed bridge cadence. A busy loop can exhaust the
    // per-device challenge budget before native discovery completes.
    let nextRound = 0;
    const bridge = async () => {
      const wait = nextRound - Date.now();
      if (wait > 0) await new Promise((done) => setTimeout(done, wait));
      nextRound = Date.now() + 6000;
      return run(process.execPath, [cli, "bridge", configFile], {
        env: { ...process.env, NODE_EXTRA_CA_CERTS: cert },
      });
    };
    await page.locator("#close").click();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    const until = Date.now() + 12000;
    while (!endpoint.subscribed && Date.now() < until)
      await new Promise((r) => setTimeout(r, 100));
    assert.ok(endpoint.subscribed, "authenticated phone WebSocket");
    await openChatConnections(page);
    const phoneId = (await page.locator("#device-id").textContent()).trim();
    assert.match(phoneId, /^[a-f0-9]{32}$/);
    endpoint.trackPhonePresence = observePresence;
    page.on("response", observeHTTP);
    // Renew immediately before the first bridge round. The local office
    // rejects presence once, but the inbound mail cursor must still advance.
    const renew = async () => {
      await openManualTransfer(page);
      await page
        .getByText("Check post-office replies", { exact: true })
        .click();
      await page.waitForFunction(
        () => !document.getElementById("pull-mail").disabled,
      );
      assert.equal(
        await page.locator("#office-status").innerText(),
        "Post-office check complete.",
      );
    };
    await renew();
    const first = await bridge();
    assert.equal(rejectPresence, false);
    assert.match(first.stderr, /Mail synced. Presence refresh unavailable/);
    assert.ok(
      JSON.parse(await readFile(join(dir, "cursor.json"), "utf8")).inbound > 0,
    );
    await renew();
    const setupEnd = Date.now();
    // The first inbound transfer now exists on the LAN. A newly opted-in
    // bridge must start beyond that history and pin the approved phone.
    const existing = JSON.parse(await readFile(configFile, "utf8"));
    const beforeActivation = endpoint.deposits;
    const fresh = { ...existing, cursorFile: "fresh.json" };
    await writeFile(
      configFile,
      JSON.stringify({ ...fresh, startOnPhone: "00".repeat(32) }),
    );
    await bridge();
    await assert.rejects(readFile(join(dir, "fresh.json")), { code: "ENOENT" });
    await writeFile(
      configFile,
      JSON.stringify({ ...fresh, startOnPhone: grant.device }),
    );
    await renew();
    const second = await bridge();
    const activated = JSON.parse(
      await readFile(join(dir, "fresh.json"), "utf8"),
    );
    assert.equal(
      endpoint.deposits,
      beforeActivation,
      "No retained LAN envelope left the office",
    );
    assert.equal(activated.approved, true);
    assert.equal(activated.active, true);
    assert.ok(activated.excluded.length > 0);
    // Re-present the excluded envelopes past the checkpoint, as when a
    // native office readmits the same IDs with later commit ordinals.
    await writeFile(
      join(dir, "fresh.json"),
      JSON.stringify({ ...activated, outbound: 0 }),
    );
    const beforeReplay = endpoint.depositIds.length;
    await bridge();
    // A newly arriving native receipt is legitimate traffic during the replay.
    assert.ok(
      endpoint.depositIds
        .slice(beforeReplay)
        .every((id) => !activated.excluded.includes(id)),
      "Readmitted LAN mail remains private",
    );
    assert.ok(
      JSON.parse(await readFile(join(dir, "fresh.json"), "utf8")).outbound >=
        activated.outbound,
    );
    assert.ok(activated.outbound > 0 && activated.inbound > 0);
    console.log(
      "Passed phone-specific activation and exclusion of earlier LAN mail.",
    );
    await writeFile(configFile, JSON.stringify(existing));
    assert.doesNotMatch(second.stderr, /Presence refresh unavailable/);
    console.log(
      "Passed mail transfer during directory outage and presence recovery.",
    );
    // The gated replay spans several bridge rounds and can exhaust the
    // 15-second lease. Keep forwarding foreground renewals until the native
    // peer has consumed the original deposit, without submitting it again.
    const receivedOffice = readMatch(
      peerLines,
      /(Offline custody via public office)/,
    );
    for (let round = 0; round < 5; round++) {
      if (
        await Promise.race([
          receivedOffice.then(() => true),
          new Promise((resolve) => setTimeout(() => resolve(false), 1000)),
        ])
      )
        break;
      await renew();
      await bridge();
    }
    await receivedOffice;
    peer.stdin.write("/peers\n");
    await readMatch(
      peerLines,
      new RegExp("peer (" + phoneId + ") Browser test "),
    );
    console.log(
      "Passed phone directory introduction with the paired account name while the desktop gateway is unavailable.",
    );
    // Observe the DOM at the exact point the browser starts the receipt
    // upload. A successful final render alone would hide a slow receipt.
    const observeReply = (origins, selector, text) =>
      page.evaluate(({ origins, selector, text, mailbox }) => {
        const original = window.fetch;
        const send = WebSocket.prototype.send;
        window.replyProbe = { original, send, read: false, visible: false };
        function observe(action, body) {
          if (
            action === "read" &&
            Number.isSafeInteger(body.after) &&
            !Object.hasOwn(body, "batch")
          )
            window.replyProbe.read = true;
          if (action === "deposit" && body.mailbox === mailbox)
            window.replyProbe.visible ||= document.querySelector(selector).textContent.includes(text);
        }
        WebSocket.prototype.send = function (message) {
          if (
            origins.some(url => this.url === url.replace(/^https:/, "wss:") + "/v1/events") &&
            this.protocol === "mt-mail-v2" &&
            typeof message === "string" &&
            message.startsWith("{")
          ) {
            const { action, body } = JSON.parse(message);
            observe(action, body);
          }
          return send.call(this, message);
        };
        window.fetch = (...args) => {
          for (const action of ["read", "deposit"]) {
            if (origins.some(url => String(args[0]) === url + "/v1/" + action))
              observe(action, JSON.parse(args[1].body));
          }
          return original(...args);
        };
      }, { origins, selector, text, mailbox: grant.mailbox });
    const finishProbe = () => page.evaluate(() => {
      const { original, read, visible } = window.replyProbe;
      window.fetch = original;
      WebSocket.prototype.send = window.replyProbe.send;
      delete window.replyProbe;
      return { read, visible };
    });
    await observeReply([office], "#reply-list", "Reply through native post office");
    peer.stdin.write(
      "/account-msg " + account + " Reply through native post office\n",
    );
    await readMatch(
      peerLines,
      /(account message sent|account send failed:.*)/,
    ).then((msg) => assert.equal(msg, "account message sent"));
    const federatedReply = page.getByText("Reply through native post office", {
      exact: true,
    });
    await checkRepliesUntil(page, () => federatedReply.isVisible(), bridge);
    const observed = await finishProbe();
    assert.deepEqual(observed, { read: true, visible: true });
    console.log(
      "Passed signed mailbox page and reply visible before receipt upload.",
    );
    assert.equal(await federatedReply.count(), 1);
    // Pull the destination receipt through the same two offices. The browser
    // retains the queued event until the receipt's immutable binding verifies.
    const received = page
      .locator("#reply-list li.own")
      .filter({ hasText: "Offline custody via public office" });
    await checkRepliesUntil(
      page,
      async () => (await received.innerText()).includes("Delivered"),
      bridge,
    );
    console.log(
      "Passed bidirectional browser / public office / native post office / native recipient relay.",
    );

    if (endpoint.beforeReceipt) {
      await page.evaluate(() =>
        navigator.locks.request("mesh-talk-pwa/submission", () => {}),
      );
      assert.equal(
        endpoint.historyWires.length,
        endpoint.beforeReceipt + 1,
        "A verified receipt should recover the missed computer deposit",
      );
      assert.equal(new Set(endpoint.historyWires).size, 1);
      console.log(
        "Passed receipt-triggered recovery of a lost computer upload.",
      );
    }
    // The chat paints presence only while the details dialog is closed.
    // Keep the same relay cadence while waiting for a verified live peer.
    await page.locator("#close").click();
    const online = page.locator("#subtitle").filter({ hasText: /^Online$/ });
    const presenceDeadline = Date.now() + 90000;
    while (peerUntil <= Date.now() || !(await online.isVisible())) {
      assert.ok(
        Date.now() < presenceDeadline,
        "Expected current recipient presence over HTTPS or WSS and an online chat subtitle",
      );
      await bridge();
    }
    console.log("Passed native contact presence through the public office.");
    // A missing live socket only means disconnected. After custody settles,
    // explicitly check replies so the phone tries the stopped desktop before
    // opening Connection settings suspends foreground reads.
    await page.locator("#settings").click();
    await page.locator("#refresh").click();
    await page.waitForFunction(
      () => !document.querySelector("#refresh").disabled && history.state?.view === "chat",
    );
    await openChatConnections(page);
    // Check the failed desktop on the network that produced the failure.
    // The later synthetic online event clears observations for a fresh probe.
    await page
      .locator("#nodes li")
      .filter({ hasText: "Same-account PC" })
      .locator('[data-state="failed"], [data-state="error"]')
      .waitFor();
    // Exercise HTTPS during a WebSocket outage using the current office.
    localSocketUnavailable = true;
    for (const socket of localSockets) socket.destroy();
    // Select the native office directly. No bridge rounds or desktop HTTP
    // requests are needed for custody, replies, or recipient confirmation.
    await page.locator("#manual-office > summary").click();
    await page.locator("#office-url").fill(local);
    await page.locator("#office-key").fill(identity.publicKey);
    await page
      .getByText("Verify and save post office", { exact: true })
      .click();
    await page
      .getByText("Verified post office at " + local, { exact: true })
      .waitFor();
    await page.locator("#office-picker").scrollIntoViewIfNeeded();
    await capturePhone(page, "office-picker");
    // A saved signing key cannot stand in for access to this chat. Reject
    // the signed read once and keep the previous route and picker available.
    const prior = await page.locator("#nodes li.current bdi").textContent();
    await page.evaluate((origin) => {
      const send = window.fetch;
      window.restoreOfficeRead = () => {
        window.fetch = send;
        delete window.restoreOfficeRead;
      };
      window.fetch = (input, init) =>
        new URL(input, location.href).href === origin + "/v1/read"
          ? Promise.resolve(Response.json({}, { status: 403 }))
          : send.call(window, input, init);
    }, local);
    try {
      await page.locator("#use-backup").click();
      await page.locator("#office-status").filter({hasText: /403/}).waitFor();
      assert.equal(await page.locator("#nodes li.current bdi").textContent(), prior);
      assert.ok(await page.locator("#use-backup").isEnabled());
    } finally {
      await page.evaluate(() => window.restoreOfficeRead());
    }
    await page.locator("#use-backup").click();
    await page.locator("#details").waitFor({ state: "hidden" });
    await page.waitForFunction(
      (host) =>
        document.querySelector("#nodes li.current bdi")?.textContent === host,
      new URL(local).host,
    );
    // Drop a real custody response and replay via the other office.
    const envelopes = [];
    const track = (req) => {
      if (
        req.method() === "POST" &&
        req.url().endsWith("/v1/deposit") &&
        req.postDataJSON().mailbox === grant.mailbox
      )
        envelopes.push([new URL(req.url()).origin, req.postDataJSON().event]);
    };
    endpoint.trackDeposit = (body) => {
      if (body.mailbox === grant.mailbox) envelopes.push([office, body.event]);
    };
    page.on("request", track);
    // Reproduce one persisted pre-upgrade submission. A later route choice
    // alone must never expand its original authorization.
    await page.evaluate(() => {
      const add = IDBObjectStore.prototype.add;
      IDBObjectStore.prototype.add = function (row, ...args) {
        if (this.name === "outbox" && row.route === "office") {
          IDBObjectStore.prototype.add = add;
          row = { ...row };
          delete row.officeSet;
        }
        return add.call(this, row, ...args);
      };
    });
    loseDeposit = true;
    await page.locator("#message-text").fill("Direct native office delivery");
    await page.getByRole("button", { name: "Send", exact: true }).click();
    const sent = page
      .locator("#reply-list li.own")
      .filter({ hasText: "Direct native office delivery" });
    await sent.waitFor();
    await page
      .locator("#deliver:visible")
      .waitFor({ timeout: 30000 })
      .catch(async (error) => {
        console.log(
          "Custody failure check",
          loseDeposit,
          envelopes.map(([url]) => url),
          await page.locator("#send-status").innerText(),
          await sent.innerText(),
        );
        throw error;
      });
    assert.equal(loseDeposit, false);
    await openChatConnections(page);
    // The picker changes immediately. The transfer host updates only after
    // the selection is saved. The add-office fields hold a separate draft.
    const selectTransferOffice = async (key, url) => {
      await page.locator("#offices").selectOption(key);
      await page.waitForFunction(
        ({ key, host }) =>
          document.querySelector("#offices").value === key &&
          document.querySelector("#transfer-host").textContent === host,
        { key, host: new URL(url).host },
      );
    };
    await selectTransferOffice(key, office);
    // Losing the LAN response must not silently post the same envelope
    // through the newly selected public office, even on a manual attempt.
    assert.deepEqual(
      await page.evaluate(
        async ({ url, key }) => {
          const { localPreference, pendingWork, deliverPending } =
            await import("./outbox.js");
          const peer = await localPreference("last-recipient");
          return [
            await pendingWork(peer, { url, key }),
            await deliverPending({ url, key }, peer),
          ];
        },
        { url: office, key },
      ),
      ["route", 0],
    );
    assert.deepEqual(
      envelopes.map(([url]) => url),
      [local],
    );
    await openManualTransfer(page);
    await page.locator("#deposit").click();
    await page
      .locator("#office-status")
      .filter({ hasText: "Retry pending messages using their original route." })
      .waitFor();
    assert.equal(envelopes.length, 1);
    await selectTransferOffice(identity.publicKey, local);
    await page.locator("#deposit").click();
    await page
      .getByText("Post office confirmed custody of 1 message(s).")
      .waitFor();
    await selectTransferOffice(key, office);
    console.log("Passed original office pin after lost custody response.");
    await page.locator("#deposit").click();
    await page
      .getByText("Post office confirmed custody of 1 message(s).")
      .waitFor();
    localSocketUnavailable = false;
    delete endpoint.trackDeposit;
    page.off("request", track);
    assert.deepEqual(
      envelopes.map(([url]) => url),
      [local, local, office],
    );
    assert.ok(
      // Event ID and all signed fields must match. Both offices validate
      // signatures independently, so exclude the signature bytes themselves.
      envelopes[0][1].slice(0, -128) === envelopes[1][1].slice(0, -128) &&
        envelopes[0][1].slice(0, -128) === envelopes[2][1].slice(0, -128),
      "unchanged encrypted envelope after switching offices",
    );
    // Require actual native delivery before any bridge can replay the copy.
    await readMatch(peerLines, /(Direct native office delivery)/);
    await bridge();
    await selectTransferOffice(identity.publicKey, local);
    if (!process.env.PWA_TEST_WATCH) {
      await page.locator("#close").click();
      await page.locator("#return").click();
      await page.locator("#recent").waitFor();
      await observeReply([local, office], "#preview", "Direct native office reply");
    }
    peer.stdin.write(
      "/account-msg " + account + " Direct native office reply\n",
    );
    assert.equal(
      await readMatch(
        peerLines,
        /(account message sent|account send failed:.*)/,
      ),
      "account message sent",
    );
    if (!process.env.PWA_TEST_WATCH) {
      await page
        .locator("#preview")
        .filter({ hasText: /^Direct native office reply$/ })
        .waitFor({ timeout: 30000 });
      await page.locator("#recent .unread-count").waitFor();
      await page.waitForFunction(() => window.replyProbe.visible, undefined, { timeout: 5000 });
      assert.ok((await finishProbe()).visible, "List preview must precede receipt upload");
      await capturePhone(page, "inbox-reply");
      await page.locator("#recent").click();
      await sent.filter({ hasText: "Delivered" }).waitFor({ timeout: 30000 });
      await openChatConnections(page);
      if (!(await page.locator("#office-settings").evaluate((el) => el.open)))
        await page.locator("#office-settings > summary").click();
      console.log(
        "Passed foreground inbox preview and unread badge without opening a chat.",
      );
    }
    const reply = page
      .locator("#reply-list")
      .getByText("Direct native office reply", { exact: true });
    await checkRepliesUntil(page, async () => {
      const received = await reply.isVisible();
      const delivered = (await sent.innerText()).includes("Delivered");
      if (process.env.PWA_TRACE_OFFICE)
        console.log("Native reply check", {
          received,
          delivered,
          activeOffice:
            (await page.locator("#nodes li.current bdi").textContent()) ===
            new URL(local).host,
        });
      return received && delivered;
    });
    assert.equal(await reply.count(), 1);
    await page.locator("#close").click();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await online.waitFor({ timeout: 25000 });
    // Presence paints before the separate signed subscription handshake.
    const watchDeadline = Date.now() + 10000;
    while (
      !(process.env.PWA_TEST_WATCH ? phoneWatch : sockets) &&
      Date.now() < watchDeadline
    )
      await new Promise((r) => setTimeout(r, 100));
    assert.ok(
      process.env.PWA_TEST_WATCH ? phoneWatch : sockets,
      "authenticated native subscription",
    );
    console.log("Passed public WSS and native", sockets ? "WSS" : "long poll");
    await openChatConnections(page);
    await page
      .locator("#history-sync")
      .filter({ hasText: /History sync pending|Couldn’t verify PC history/ })
      .waitFor();
    // Require an acknowledged renewal on the native session. The
    // long-poll cohort deliberately rejects every upgrade and keeps HTTPS.
    const renewed = process.env.PWA_TEST_WATCH
      ? page.waitForResponse(
          (r) =>
            r.url() === local + "/v1/presence" &&
            r.request().method() === "POST" &&
            r.status() === 200,
          { timeout: 18000 },
        )
      : page.evaluate(async ({ local, device }) => {
          const url = local.replace(/^https:/, "wss:") + "/v1/events";
          const send = WebSocket.prototype.send;
          const controller = new AbortController();
          let timeout;
          try {
            await new Promise((resolve, reject) => {
              timeout = setTimeout(() => reject(Error("Missing native signed presence renewal")), 18000);
              WebSocket.prototype.send = function (message) {
                if (this.url === url && this.protocol === "mt-mail-v2" &&
                    typeof message === "string" && message.startsWith("{")) {
                  const { action, id, body } = JSON.parse(message);
                  if (action === "presence" && body.device === device) {
                    this.addEventListener("message", ({ data }) => {
                      if (typeof data !== "string" || !data.startsWith("{")) return;
                      const answer = JSON.parse(data);
                      if (answer.id === id && answer.status === 200 && answer.value?.expires > 0)
                        resolve();
                    }, { signal: controller.signal });
                  }
                }
                return send.call(this, message);
              };
            });
          } finally {
            clearTimeout(timeout);
            controller.abort();
            WebSocket.prototype.send = send;
          }
        }, { local, device: grant.device });
    await Promise.all([online.waitFor({ state: "detached", timeout: 19000 }), renewed]);
    // HTTPS and socket proofs share a device budget across Worker restarts.
    // Let setup charges expire before the independent replica and transfer
    // burst. Keep the timed presence check above and denial checks intact.
    const remaining = remainingSetupWindow(setupEnd, Date.now());
    if (remaining) await delay(remaining);
    const replicas = await page.evaluate(
      async (offices) => {
        const { localPreference, directoryExchange } =
          await import("./outbox.js");
        const peer = await localPreference("last-recipient");
        const snapshot = {
          revision: Date.now(),
          contacts: [
            {
              ...peer,
              name: "Private fixture",
              avatar: "data:image/png;base64,AA==",
              avatarRevision: "42",
            },
          ],
        };
        await directoryExchange(offices, peer, snapshot);
        const reads = [];
        for (const office of offices) {
          const restored = await directoryExchange([office], peer);
          reads.push([
            restored?.contacts[0]?.name,
            restored?.contacts[0]?.avatarRevision,
            restored?.contacts[0]?.avatar,
          ]);
        }
        const removed = { revision: snapshot.revision + 1, contacts: [] };
        await directoryExchange(offices, peer, removed);
        await directoryExchange(offices, peer, snapshot);
        for (const office of offices)
          reads.push(
            (await directoryExchange([office], peer))?.contacts.length,
          );
        return reads;
      },
      [
        { url: local, key: identity.publicKey },
        { url: office, key },
      ],
    );
    const expected = ["Private fixture", "42", "data:image/png;base64,AA=="];
    assert.deepEqual(replicas, [expected, expected, 0, 0]);
    console.log(
      "Passed account lease renewal in settings, chat indicator expiry and encrypted contact, avatar and removal replication through both offices.",
    );
    console.log(
      "Passed direct browser / native post-office two-way delivery with the desktop gateway unavailable.",
    );
    await page
      .locator("#nodes li.current")
      .getByText("Post office · Loopback")
      .waitFor();

    // A single-use confirmation applies only to the selected legacy ids,
    // the saved source and an already approved destination including its URL.
    assert.deepEqual(await page.evaluate(async ({ local, office }) => {
      const { localPreference, queueText, deliverPending } = await import("./outbox.js");
      const peer = await localPreference("last-recipient");
      const id = await queueText(peer, "Confirmed legacy change", local);
      const permit = {
        current: () => true,
        explicitRetry: true,
        confirmedMove: { from: local.key, to: office.key },
        eventIds: [id],
      };
      const { changeAccess } = await import("./office-access.js");
      await changeAccess(office, "disable");
      const paused = await deliverPending(office, peer, permit);
      await changeAccess(office, "enable");
      return [
        paused,
        await deliverPending(office, peer, { eventIds: [id] }),
        await deliverPending(office, peer, { ...permit, eventIds: [] }),
        await deliverPending(office, peer, { ...permit, current: () => false }),
        await deliverPending({ ...office, url: local.url }, peer, permit),
        await deliverPending(office, peer, permit),
        await deliverPending(office, peer, permit),
      ];
    }, { local: { url: local, key: identity.publicKey }, office: { url: office, key } }),
    [0, 0, 0, 0, 0, 1, 0]);
    await bridge();
    await readMatch(peerLines, /Confirmed legacy change/);
    await page.locator("#close").click();
    // The selected LAN office still accepts the signed HTTPS deposit, but
    // its response is lost. A newly queued message already has both grants.
    localSocketUnavailable = true;
    for (const socket of localSockets) socket.destroy();
    // A browser transport can repeat a POST on its own after a lost
    // response. The one-use proof has already been consumed. The signed
    // recipient receipt should clear the stale denial without any resend.
    spentDeposit = true;
    await page.locator("#message-text").fill("Committed before refusal");
    await page.getByRole("button", { name: "Send", exact: true }).click();
    const committed = page.locator("#reply-list li.own").filter({ hasText: "Committed before refusal" });
    await readMatch(peerLines, /Committed before refusal/);
    await bridge();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await committed.filter({ hasText: "Delivered" }).waitFor({timeout: 30000});
    await page.locator("#deliver").waitFor({state:"hidden"});
    assert.equal(spentDeposit, false);
    assert.doesNotMatch(await page.locator("#send-status").textContent(), /denied/i);
    console.log("Passed verified receipt after a spent challenge with no stale retry.");
    envelopes.length = 0;
    page.on("request", track);
    endpoint.trackDeposit = (body) => {
      if (body.mailbox !== grant.mailbox) return;
      if (stalledAt !== undefined) fallbackMs ??= performance.now() - stalledAt;
      envelopes.push([office, body.event]);
    };
    stallAfterCommit = true;
    loseDeposit = true;
    await page.locator("#message-text").fill("Automatic office retry");
    await page.getByRole("button", { name: "Send", exact: true }).click();
    const automatic = page.locator("#reply-list li.own").filter({ hasText: "Automatic office retry" });
    await automatic.waitFor();
    await waitForCommit(
      () => !loseDeposit && envelopes.some(([url]) => url === office),
      "Missing same-envelope fallback after a lost authenticated LAN response",
      100,
      25000,
    ).catch(async (error) => {
      console.log("Failover fixture", {
        lost: !loseDeposit,
        lostReplays,
        via: envelopes.map(([url]) => url === local ? "LAN" : "public"),
        state: await page.locator("#send-status").textContent(),
        target: await automatic.textContent(),
        selected: await page.locator("#nodes li.current bdi").textContent(),
      });
      throw error;
    });
    localSocketUnavailable = false;
    stallAfterCommit = false;
    delete endpoint.trackDeposit;
    page.off("request", track);
    assert.ok(fallbackMs < 12000, `Stalled office blocked the backup for ${fallbackMs} ms`);
    const copies = envelopes.filter(([, event]) => event.slice(0, 64) === envelopes[0][1].slice(0, 64));
    assert.deepEqual(copies.map(([url]) => url), [local, office]);
    assert.equal(copies[0][1].slice(0, -128), copies[1][1].slice(0, -128));
    await readMatch(peerLines, /Automatic office retry/);
    await bridge();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await automatic.filter({ hasText: "Delivered" }).waitFor({ timeout: 30000 });
    assert.equal(await automatic.count(), 1);
    await openChatConnections(page);
    console.log("Passed confirmed legacy retry and automatic failover with one sealed event and receipt.", { lostReplays, fallbackMs });
    await phones.exchange({ url: local, key: identity.publicKey });
    await crossing.crossed({ url: local, key: identity.publicKey });
    if (live)
      await live.check({
        dir,
        cli,
        local: { url: local, key: identity.publicKey },
        cert,
      });
    // Only the bridge moves this copy. The phone is offline and the PC has
    // not accepted a direct history request since the office submission.
    const historyConfig = join(dir, "history-bridge.json");
    await writeFile(
      historyConfig,
      JSON.stringify({
        ...existing,
        mailbox: historyGrant.mailbox,
        cursorFile: "history-cursor.json",
        presence: false,
      }),
    );
    await page.evaluate(async () => {
      const { savedBinding } = await import("./device.js");
      const { fingerprint } = await import("./wire.js");
      const { localPreference } = await import("./outbox.js");
      const peer = await localPreference("last-recipient");
      const account = await fingerprint(
        "mesh-talk-account-v1",
        Uint8Array.from((await savedBinding()).certificate.account_ed25519_pub),
      );
      await new Promise((ready) =>
        navigator.locks.request(
          "mesh-talk-pwa/dm/" + account + "/" + peer.device + "/history",
          () =>
            new Promise((unlock) => {
              window.unlockHistory = unlock;
              ready();
            }),
        ),
      );
    });
    await page.context().setOffline(true);
    try {
      await run(process.execPath, [cli, "bridge", historyConfig], {
        env: { ...process.env, NODE_EXTRA_CA_CERTS: cert },
      });
      const progress = JSON.parse(
        await readFile(join(dir, "history-cursor.json"), "utf8"),
      );
      assert.ok(
        progress.inbound > 0,
        "Missing independent account mailbox deposit",
      );
      await restoreGateway(udp);
    } finally {
      await page.context().setOffline(false);
    }
    await waitForCommit(
      () =>
        page.evaluate(async () => {
          const { accountChat } = await import("./recipient.js");
          const { localPreference } = await import("./outbox.js");
          const answer = await accountChat(
            await localPreference("last-recipient"),
          );
          return [
            "Offline custody via public office",
            "Direct native office delivery",
          ].every(
            (text) =>
              answer.messages.filter((m) => m.own && m.text === text).length ===
              1,
          );
        }),
      "Missing independent desktop history before phone backfill",
      1000,
      60000,
    );
    await page.evaluate(() => window.unlockHistory());
    console.log(
      "Passed independent encrypted office history import before phone backfill.",
    );
    // A phone already using a post office may never have read displayName.
    // Remove only the synthetic cached name, then check that the next lease
    // uses the original authenticated desktop identity without a route switch.
    await page.evaluate(
      async ({ url, key }) => {
        const { localPreference, replies } = await import("./outbox.js");
        const { savedBinding } = await import("./device.js");
        const { hex } = await import("./wire.js");
        const binding = await savedBinding();
        const nameKey =
          "profile/" +
          hex(binding.certificate.account_ed25519_pub) +
          "/" +
          hex(binding.source.ed25519_pub);
        await localPreference(nameKey, null);
        await replies(await localPreference("last-recipient"), true, {
          url,
          key,
          presence: true,
        });
        window.testProfileReady = async () =>
          (await localPreference(nameKey)) === "Browser test";
      },
      { url: local, key: identity.publicKey },
    );
    await page.waitForFunction(() => window.testProfileReady());
    // Drop the sealed acknowledgement after the desktop commits. The next
    // wake must retry the same logical IDs even without an open conversation.
    await page.evaluate(async () => {
      const { resumeSentHistory } = await import("./outbox.js");
      const { savedBinding, openDatabase } = await import("./device.js");
      const original = window.fetch;
      let lost = false;
      window.fetch = async (...args) => {
        const reply = await original(...args);
        if (reply.ok && reply.url.endsWith("/v1/account-chat")) {
          await reply.arrayBuffer();
          lost = true;
          throw new TypeError("Lost history acknowledgement");
        }
        return reply;
      };
      try {
        await resumeSentHistory(await savedBinding()).catch(() => {});
      } finally {
        window.fetch = original;
      }
      if (!lost) throw Error("Did not exercise lost acknowledgement");
      const db = await openDatabase();
      try {
        const count = await new Promise((resolve, reject) => {
          const query = db
            .transaction("sentHistory")
            .objectStore("sentHistory")
            .count();
          query.onsuccess = () => resolve(query.result);
          query.onerror = () => reject(query.error);
        });
        if (count < 2) throw Error("Lost response retired pending history");
      } finally {
        db.close();
      }
    });
    // A foreground wake while still on the office should import both delivered
    // texts into the paired desktop, without another send to the contact.
    await page.evaluate(
      async ({ url, key }) => {
        const { localPreference, replies } = await import("./outbox.js");
        const { accountChat } = await import("./recipient.js");
        const peer = await localPreference("last-recipient");
        await replies(peer, true, { url, key }, false, true);
        window.testHistoryReady = async () => {
          const { messages } = await accountChat(peer);
          return [
            "Offline custody via public office",
            "Direct native office delivery",
          ].every(
            (text) =>
              messages.filter((m) => m.own && m.text === text).length === 1,
          );
        };
      },
      { url: local, key: identity.publicKey },
    );
    await waitForCommit(
      () => page.evaluate(() => window.testHistoryReady()),
      "Missing desktop history acknowledgement",
      1000,
      30000,
    );
    await waitForCommit(
      () =>
        page.evaluate(async () => {
          const { openDatabase } = await import("./device.js");
          const db = await openDatabase();
          try {
            const count = await new Promise((resolve, reject) => {
              const request = db
                .transaction("sentHistory")
                .objectStore("sentHistory")
                .count();
              request.onsuccess = () => resolve(request.result);
              request.onerror = () => reject(request.error);
            });
            return count === 0;
          } finally {
            db.close();
          }
        }),
      "Unacknowledged phone sent history",
      250,
      30000,
    );
    await page.evaluate(async () => {
      const { localPreference } = await import("./outbox.js");
      const { accountChat } = await import("./recipient.js");
      const peer = await localPreference("last-recipient");
      const { messages } = await accountChat(peer);
      const copies = messages
        .filter(
          (m) =>
            m.own &&
            [
              "Offline custody via public office",
              "Direct native office delivery",
            ].includes(m.text),
        )
        .map(({ id, text, clock }) => ({ id, text, clock }));
      if (
        copies.length !== 2 ||
        !(await accountChat(peer, undefined, copies)).copied
      )
        throw Error("Missing history acknowledgement");
      const replay = await accountChat(peer);
      for (const { id, clock } of copies) {
        if (
          replay.messages.filter(
            (m) => m.own && m.id === id && m.clock === clock,
          ).length !== 1
        )
          throw Error("History replay changed a logical message");
      }
    });
    console.log(
      "Passed office sent history recovery and idempotent replay on the paired desktop.",
    );
    console.log(
      "Passed account nickname recovery while still using the native office.",
    );
    await page.locator("#close").click();
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await page.waitForFunction(
      () => !document.querySelector("#refresh").disabled,
    );
    await openChatConnections(page);
    await page
      .locator("#history-sync")
      .filter({ hasText: "My PC has the last delivered post office message." })
      .waitFor();
    // Reopening details must reuse the verified result, without another
    // account-chat request or a transient checking state.
    await page.locator("#close").click();
    await page.waitForFunction(() => history.state?.view === "chat");
    const detailReads = [];
    const observeRead = (request) => {
      if (request.url().endsWith("/v1/account-chat"))
        detailReads.push(request.method());
    };
    page.on("request", observeRead);
    try {
      await openChatConnections(page);
      await page
        .locator("#history-sync")
        .filter({
          hasText: "My PC has the last delivered post office message.",
        })
        .waitFor();
      assert.deepEqual(detailReads, []);
    } finally {
      page.off("request", observeRead);
    }
    await page
      .locator("#nodes li.current")
      .getByText("Same-account PC · Loopback")
      .waitFor();
    await page
      .locator("#nodes li")
      .getByText("Backup", { exact: true })
      .waitFor();
    assert.equal(
      await page.locator("#route-status").innerText(),
      "Automatic · My computer",
    );
    await page.locator("#close").click();
    // Closing the sheet pops its same-document entry before reload.
    await page.waitForFunction(() => history.state?.view === "chat");
    await page.reload();
    await page.locator("#compose:visible").waitFor();
    await openChatConnections(page);
    await page.locator("#office-settings > summary").click();
    assert.equal(
      await page.locator("#route-status").innerText(),
      "Automatic · My computer",
    );
    await capturePhone(page, "backup");
    // Exercise two real saved grants after reload, with no route button clicks.
    await page.locator("#close").click();
    await page.waitForFunction(
      () =>
        history.state?.view === "chat" &&
        !document.querySelector("#refresh").disabled,
    );
    const rounds = Number(process.env.PWA_TEST_SWITCH_ROUNDS ?? 0);
    assert.ok(Number.isSafeInteger(rounds) && rounds >= 0 && rounds <= 60);
    const timing = [];
    const outcomes = [];
    const logStatus = (response) => {
      const path = new URL(response.url()).pathname;
      if (["/v1/challenge", "/v1/account-chat", "/v1/read"].includes(path)) {
        outcomes.push([
          new URL(response.url()).origin === office
            ? "public"
            : new URL(response.url()).origin === local
              ? "LAN"
              : "PC",
          path,
          response.status(),
        ]);
        if (outcomes.length > 12) outcomes.shift();
      }
    };
    page.on("response", logStatus);
    try {
      // Exercise sustained recovery under the real 60 challenges/device/minute
      // budget. Zero spacing explicitly selects burst/overload coverage.
      const spacing = Number(process.env.PWA_TEST_SWITCH_SPACING_MS ?? 6000);
      assert.ok(
        Number.isSafeInteger(spacing) && spacing >= 0 && spacing <= 60000,
      );
      let nextSwitch = 0;
      for (let round = 1; round <= Math.max(1, rounds); round++) {
        if (nextSwitch > Date.now())
          await new Promise((resolve) =>
            setTimeout(resolve, nextSwitch - Date.now()),
          );
        nextSwitch = Date.now() + spacing;
        await page.evaluate((local) => {
          const fetch = window.fetch;
          window.restorePrimary = () => {
            window.fetch = fetch;
            delete window.restorePrimary;
          };
          window.fetch = (input, ...args) => {
            const url = new URL(input, location.href);
            if (url.pathname === "/v1/account-chat" || url.origin === local)
              return Promise.reject(new TypeError("Primary routes offline"));
            return fetch.call(window, input, ...args);
          };
        }, local);
        try {
          await page.evaluate(() => window.dispatchEvent(new Event("online")));
          await page.waitForFunction(
            (host) =>
              !document.querySelector("#refresh").disabled &&
              document.querySelector("#nodes li.current bdi")?.textContent ===
                host,
            new URL(office).host,
          );
          const saved = await page.evaluate(async () => {
            const { localPreference } = await import("./outbox.js");
            const peer = await localPreference("last-recipient");
            const route = await localPreference(
              "route/" + peer.account + "/" + peer.device,
            );
            return [
              route.office?.url,
              route.backup?.url,
              route.backups?.length,
            ];
          });
          assert.deepEqual(saved, [office, local, 2]);
        } finally {
          await page.evaluate(() => window.restorePrimary());
        }
        const limited = round === 1 && rounds > 0;
        if (limited)
          await page.evaluate((office) => {
            const fetch = window.fetch;
            let rejected = 0;
            window.restoreChallenge = () => {
              window.fetch = fetch;
              delete window.restoreChallenge;
              return rejected;
            };
            window.fetch = (input, ...args) => {
              if (
                new URL(input, location.href).href ===
                office + "/v1/challenge"
              ) {
                rejected++;
                return Response.json({}, { status: 429 });
              }
              return fetch.call(window, input, ...args);
            };
          }, office);
        let rejected = 0;
        try {
          await page.evaluate(() => window.dispatchEvent(new Event("online")));
          await page.waitForFunction(
            () => !document.querySelector("#refresh").disabled,
          );
          await page.waitForFunction(() =>
            document
              .querySelector("#nodes li.current strong")
              ?.textContent.includes("Same-account PC"),
          );
        } finally {
          if (limited)
            rejected = await page.evaluate(() => window.restoreChallenge());
        }
        if (limited) assert.ok(rejected, "Missing office challenge 429");
        if (rounds) timing.push(await verifySwitch(round));
      }
    } catch (error) {
      console.error("Route recovery failed", {
        completed: timing.length,
        outcomes,
      });
      throw error;
    } finally {
      page.off("response", logStatus);
    }
    if (timing.length) {
      const p95 = (index) =>
        timing.map((row) => row[index]).sort((a, b) => a - b)[
          Math.ceil(rounds * 0.95) - 1
        ];
      console.log("Automatic route return", {
        rounds,
        receivedP95Ms: p95(0),
        deliveredP95Ms: p95(1),
      });
    }
    await openChatConnections(page);
    await checkRuntime("MT-PWA-021", "browser_runtime", async () => {
      await page
        .locator("#nodes li.current")
        .getByText("Same-account PC · Loopback")
        .waitFor();
    });
    console.log(
      "Passed automatic second-office failover after reload and authenticated PC return.",
    );
    // A denied computer read must not switch to either configured office.
    await page.locator("#close").click();
    await page.waitForFunction(
      () =>
        history.state?.view === "chat" &&
        !document.querySelector("#refresh").disabled,
    );
    const savedRoute = () =>
      page.evaluate(async () => {
        const { localPreference } = await import("./outbox.js");
        const peer = await localPreference("last-recipient");
        const route = await localPreference(
          "route/" + peer.account + "/" + peer.device,
        );
        return [
          route.office?.url ?? null,
          route.backup?.url,
          route.backups.map((entry) => entry.url),
        ];
      });
    const beforeDenial = await savedRoute();
    assert.equal(beforeDenial[2].length, 2);
    await page.evaluate(() => {
      const original = window.fetch;
      let denied = 0;
      window.fetch = (input, ...args) => {
        const url = new URL(input.url ?? input, location.href);
        if (url.pathname === "/v1/account-chat") {
          denied++;
          return Promise.resolve(Response.json({}, { status: 403 }));
        }
        return original.call(window, input, ...args);
      };
      window.endDeniedRead = () => {
        window.fetch = original;
        delete window.endDeniedRead;
        return denied;
      };
      document.querySelector("#refresh").click();
    });
    let deniedReads;
    try {
      await page.waitForFunction(() => !document.querySelector("#refresh").disabled);
      assert.match(
        await page.locator("#nodes li.current strong").innerText(),
        /Same-account PC/,
      );
      assert.deepEqual(await savedRoute(), beforeDenial);
    } finally {
      deniedReads = await page.evaluate(() => window.endDeniedRead());
    }
    assert.ok(deniedReads > 0, "Expected a rejected computer chat read");
    console.log("Passed rejected desktop read without changing the active or saved route.");

    // Drop connectivity between selecting the backup and committing its route.
    await page.evaluate(() => {
      const put = IDBObjectStore.prototype.put;
      const fetch = window.fetch;
      window.lateReads = [];
      IDBObjectStore.prototype.put = function (value, key) {
        const request = put.apply(this, arguments);
        if (typeof key === "string" && key.startsWith("route/")) {
          IDBObjectStore.prototype.put = put;
          Object.defineProperty(navigator, "onLine", {
            value: false,
            configurable: true,
          });
          window.savedOffline = true;
          window.dispatchEvent(new Event("offline"));
        }
        return request;
      };
      window.fetch = (...args) => {
        if (window.savedOffline)
          window.lateReads.push(new URL(args[0], location.href).pathname);
        if (String(args[0]).endsWith("/v1/account-chat"))
          return Promise.reject(new TypeError("PC offline"));
        return fetch(...args);
      };
      window.restoreRead = () => {
        window.fetch = fetch;
        delete navigator.onLine;
        return window.lateReads;
      };
      document.querySelector("#refresh").click();
    });
    await page.waitForFunction(
      () => window.savedOffline && !document.querySelector("#refresh").disabled,
    );
    assert.deepEqual(await page.evaluate(() => window.restoreRead()), []);
    console.log(
      "Passed offline transition during backup persistence without a late request.",
    );
    // The interruption persisted an office route. Reopen it without a
    // manual override. Keep the desktop unavailable until the sheet opens.
    // Intercept before the service worker. Browser routing can miss requests
    // handled by a controlling worker on the first read after reload.
    await page.addInitScript(() => {
      if (window !== top || !sessionStorage.removeDesktopOnce) return;
      sessionStorage.removeItem("removeDesktopOnce");
      const original = window.fetch;
      // The same signed list can arrive from a contacts response or a
      // replicated gateway snapshot over HTTPS or WSS. Keep the latter
      // unavailable until the explicit desktop refresh has completed.
      const request = navigator.locks.request;
      navigator.locks.request = function (name, ...args) {
        if (name.startsWith("gateway-hints-v1/"))
          return Promise.reject(new DOMException("Replica offline", "AbortError"));
        return request.call(this, name, ...args);
      };
      window.restoreHintReplica = () => {
        navigator.locks.request = request;
        delete window.restoreHintReplica;
      };
      window.fetch = (input, ...args) => {
        if (
          ["/v1/account-chat", "/v1/gateways", "/v1/contacts"].includes(
            new URL(input.url ?? input, location.href).pathname,
          )
        )
          return Promise.reject(new TypeError("Desktop offline during reload"));
        return original.call(window, input, ...args);
      };
      window.restoreDesktopRead = () => {
        window.fetch = original;
        delete window.restoreDesktopRead;
      };
    });
    // Model a phone that saved the LAN list before a public office was added.
    await page.evaluate(async () => {
      const { savedBinding } = await import("./device.js");
      const { localPreference } = await import("./outbox.js");
      const { hex } = await import("./wire.js");
      const b = await savedBinding();
      const key =
        "paired-offices/" +
        hex(b.certificate.account_ed25519_pub) +
        "/" +
        hex(b.source.ed25519_pub);
      const hints = await localPreference(key);
      if (hints.length !== 2) throw Error("Expected two desktop hints");
      await localPreference(key, hints.slice(1));
      sessionStorage.removeDesktopOnce = "1";
    });
    await page.reload();
    await page.locator("#compose:visible").waitFor();
    await openChatConnections(page);
    await page
      .locator("#nodes li.current")
      .getByText("Post office · Loopback")
      .waitFor();
    await capturePhone(page, "use-office");
    const choices = page.locator("#office-options > button");
    assert.equal(await choices.count(), 1);
    await page.evaluate(() => window.restoreDesktopRead());
    await page.locator("#office-settings > summary").click();
    await page.getByText("Office list updated.", { exact: true }).waitFor();
    assert.equal(await choices.count(), 2);
    await page.evaluate(() => window.restoreHintReplica());
    assert.equal(
      await choices.first().innerText(),
      "Connect · " + new URL(office).host,
    );
    await page.evaluate(() => {
      // A background directory refresh can use the same endpoint. Keep the
      // simulated outage in force for the full failed interaction.
      const original = window.fetch;
      let rejected = 0;
      window.restoreOfficeRefresh = () => {
        window.fetch = original;
        delete window.restoreOfficeRefresh;
        return rejected;
      };
      window.fetch = (input, ...args) => {
        if (
          ["/v1/gateways", "/v1/account-chat"].includes(
            new URL(input.url ?? input, location.href).pathname,
          )
        ) {
          rejected++;
          return Promise.reject(new TypeError("PC unavailable"));
        }
        return original.call(window, input, ...args);
      };
    });
    await page.locator("#refresh-offices").click();
    await page
      .locator("#hint-status")
      .filter({ hasText: "Couldn’t update" })
      .waitFor();
    assert.equal(await choices.count(), 2);
    assert.ok(await page.evaluate(() => window.restoreOfficeRefresh()) > 0);
    await page.locator("#refresh-offices").click();
    await page.getByText("Office list updated.", { exact: true }).waitFor();
    console.log(
      "Passed stale office list recovery, offline retention and retry without leaving the selected office.",
    );
    await page.locator("#close").click();
    await page.waitForFunction(
      () =>
        history.state?.view === "chat" &&
        !document.querySelector("#refresh").disabled,
    );
    await page.evaluate(() => window.dispatchEvent(new Event("online")));
    await page.waitForFunction(() =>
      document
        .querySelector("#nodes li.current strong")
        ?.textContent.includes("Same-account PC"),
    );
    await openChatConnections(page);
    await capturePhone(page, "use-desktop");
    if (!process.env.PWA_TEST_WATCH) {
      await page.waitForFunction(
        () =>
          Array.from(document.querySelectorAll("#nodes small")).filter((el) =>
            el.textContent.startsWith("Connected"),
          ).length >= 3,
      );
      console.log(
        "Passed simultaneous authenticated desktop, LAN and public WSS.",
      );
    }
    await capturePhone(page, "use-backup");
    assert.equal(
      await page.locator("#route-status").innerText(),
      "Automatic · My computer",
    );
    console.log(
      "Passed desktop recovery after office delivery with fallback retained across reload.",
    );
  } finally {
    page.off("response", observeHTTP);
    endpoint.trackPhonePresence = undefined;
    await Promise.all([phones.close(), crossing.close()]);
    if (relay.exitCode === null && relay.signalCode === null)
      relay.kill("SIGTERM");
    await exit;
  }
}
