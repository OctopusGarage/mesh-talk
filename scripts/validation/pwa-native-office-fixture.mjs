import assert from "node:assert/strict";
import { spawn, execFile } from "node:child_process";
import { promisify } from "node:util";
import { createSocket } from "node:dgram";
import { createServer as tlsServer } from "node:https";
import { createServer } from "node:net";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { join, resolve } from "node:path";
import { writeFile } from "node:fs/promises";

const run = promisify(execFile);
async function checkRepliesUntil(page, matches, advance) {
  const deadline = Date.now() + 90000;
  while (!(await matches())) {
    assert.ok(
      Date.now() < deadline,
      "Expected mail through the selected office",
    );
    if (advance) await advance();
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

export async function verifyNativeOffice({
  page,
  origin,
  tls,
  listen,
  grant,
  dir,
  root,
  office,
  key,
  worker,
  admin,
  peer,
  peerLines,
  readMatch,
  account,
  cert,
}) {
  const cli = join(root, "office-cli.mjs"),
    configFile = join(dir, "bridge.json");
  const { stdout } = await run(process.execPath, [
    cli,
    "keygen",
    join(dir, "bridge-key"),
  ]);
  const bridgeGrant = { ...grant, device: stdout.trim(), role: "bridge" };
  const response = await worker.dispatchFetch("https://office.test/v1/grant", {
    method: "POST",
    headers: { Authorization: admin },
    body: JSON.stringify(bridgeGrant),
  });
  assert.equal(response.status, 200);
  const grants = join(dir, "grants.json");
  await writeFile(grants, JSON.stringify([grant, bridgeGrant]));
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
      origin,
    ],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  const exit = once(relay, "exit");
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
    const phoneId = (await page.locator("#device-id").innerText()).trim();
    peer.stdin.write("/verify-peer " + phoneId + "\n");
    await readMatch(peerLines, /(peer verified for automatic DM recovery)/);
    const url = "http://127.0.0.1:" + http;
    const identity = await (
      await fetch(url + "/v1/identity", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ client: "01".repeat(32) }),
      })
    ).json();
    const local = await listen(
      tlsServer(tls, async (req, res) => {
        const chunks = [];
        for await (const b of req) chunks.push(b);
        try {
          const reply = await fetch(url + req.url, {
            method: req.method,
            headers: req.headers,
            ...(chunks.length ? { body: Buffer.concat(chunks) } : {}),
          });
          res.writeHead(reply.status, Object.fromEntries(reply.headers));
          res.end(Buffer.from(await reply.arrayBuffer()));
        } catch {
          res.writeHead(502);
          res.end();
        }
      }),
    );
    await writeFile(
      configFile,
      JSON.stringify({
        keyFile: "bridge-key",
        cursorFile: "cursor.json",
        account: grant.account,
        mailbox: grant.mailbox,
        local: { url: local, key: identity.publicKey },
        remote: { url: office, key },
      }),
    );
    const bridge = () =>
      run(process.execPath, [cli, "bridge", configFile], {
        env: { ...process.env, NODE_EXTRA_CA_CERTS: cert },
      });
    await bridge();
    await readMatch(peerLines, /(Offline custody via public office)/);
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

    // Select the native office directly. No bridge rounds or desktop HTTP
    // requests are needed for custody, replies, or recipient confirmation.
    await page.locator("#office-url").fill(local);
    await page.locator("#office-key").fill(identity.publicKey);
    await page
      .getByText("Verify and save post office", { exact: true })
      .click();
    await page
      .getByText("Verified post office at " + local, { exact: true })
      .waitFor();
    await page.locator("#use-office").click();
    await page.locator("#message-text").fill("Direct native office delivery");
    await page.getByRole("button", { name: "Send", exact: true }).click();
    const sent = page
      .locator("#reply-list li.own")
      .filter({ hasText: "Direct native office delivery" });
    await sent.waitFor();
    await page
      .locator("#reply-list li.own")
      .filter({ hasText: "Held by post office" })
      .last()
      .waitFor();
    await page.locator("#settings").click();
    await readMatch(peerLines, /(Direct native office delivery)/);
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
    const reply = page.getByText("Direct native office reply", { exact: true });
    await checkRepliesUntil(
      page,
      async () =>
        (await reply.isVisible()) &&
        (await sent.innerText()).includes("Delivered"),
    );
    assert.equal(await reply.count(), 1);
    console.log(
      "Passed direct browser / native post-office two-way delivery with the desktop gateway unavailable.",
    );
  } finally {
    if (relay.exitCode === null && relay.signalCode === null)
      relay.kill("SIGTERM");
    await exit;
  }
}
