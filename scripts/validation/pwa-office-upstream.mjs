// Exercise the signed public Worker to native relay path with private TLS.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import {
  bytes,
  digest,
  hex,
  join as concat,
  officeRequestText,
  text,
} from "../../packages/web-protocol/envelope.js";
import { officeModules, prepareOffice } from "./pwa-office-fixture.mjs";

const require = createRequire(
  new URL("../../services/public-post-office/package.json", import.meta.url),
);
const { Miniflare } = require("miniflare");
const dir = await mkdtemp(join(tmpdir(), "mesh-office-upstream-"));
const children = new Map();
const sockets = new Set();
const servers = [];
let worker;
const binary = resolve(
  process.env.MESH_TALK_NODE ?? "target/debug/mesh-talk-node",
);
const account = "11".repeat(32);
const mailbox = "4d544633" + "21".repeat(28);
const admin = "Bearer " + randomUUID();

async function awaitValue(get, description) {
  const deadline = Date.now() + 14000;
  while (Date.now() < deadline) {
    const value = await get();
    if (value) return value;
    await delay(100);
  }
  throw Error(description + " was unavailable");
}

async function listen(server) {
  servers.push(server);
  server.on("connection", (socket) => {
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  return "https://127.0.0.1:" + server.address().port;
}

async function stop(child) {
  const exited = children.get(child);
  if (child.exitCode === null && child.signalCode === null)
    child.kill("SIGTERM");
  const watchdog = setTimeout(() => child.kill("SIGKILL"), 7000);
  try {
    const [code] = await exited;
    assert.equal(code, 0);
  } finally {
    clearTimeout(watchdog);
    children.delete(child);
  }
}

try {
  const openssl = (...args) =>
    execFileSync("openssl", args, { cwd: dir, stdio: "ignore" });
  openssl(
    "req",
    "-x509",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-days",
    "1",
    "-subj",
    "/CN=Mesh Talk fixture CA",
    "-addext",
    "basicConstraints=critical,CA:TRUE",
    "-keyout",
    "ca.key",
    "-out",
    "ca.pem",
  );
  openssl(
    "req",
    "-newkey",
    "rsa:2048",
    "-nodes",
    "-subj",
    "/CN=127.0.0.1",
    "-keyout",
    "leaf.key",
    "-out",
    "leaf.csr",
  );
  await writeFile(
    join(dir, "leaf.ext"),
    "basicConstraints=CA:FALSE\nsubjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n",
  );
  openssl(
    "x509",
    "-req",
    "-in",
    "leaf.csr",
    "-CA",
    "ca.pem",
    "-CAkey",
    "ca.key",
    "-CAcreateserial",
    "-days",
    "1",
    "-extfile",
    "leaf.ext",
    "-out",
    "leaf.pem",
  );
  openssl("x509", "-in", "ca.pem", "-outform", "DER", "-out", "ca.der");
  const endpoint = await prepareOffice(
    {
      key: await readFile(join(dir, "leaf.key")),
      cert: await readFile(join(dir, "leaf.pem")),
    },
    listen,
  );
  worker = endpoint.worker = new Miniflare({
    ...(await officeModules()),
    compatibilityDate: "2026-07-01",
    durableObjects: { MAIL: { className: "AccountMail", useSQLite: true } },
    durableObjectsPersist: join(dir, "worker"),
    bindings: {
      ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
      ACCOUNT_KEYS: account,
      PWA_ORIGIN: "https://phone.test",
      NODE_SIGNING_PKCS8: endpoint.secret,
    },
  });
  const call = (action, body, authorization) =>
    worker.dispatchFetch("https://office.test/v1/" + action, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(authorization ? { Authorization: admin } : {}),
      },
      body: JSON.stringify({ account, ...body }),
    });

  const signing = await crypto.subtle.generateKey("Ed25519", false, [
    "sign",
    "verify",
  ]);
  const device = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)),
  );
  const grants = join(dir, "grants.json");
  await writeFile(
    grants,
    JSON.stringify([{ role: "bridge", account, device, mailbox }]),
  );
  const tcp = createServer().listen(0, "127.0.0.1");
  await once(tcp, "listening");
  const port = tcp.address().port;
  await new Promise((resolve) => tcp.close(resolve));
  const udp = createSocket("udp4").bind(0, "127.0.0.1");
  await once(udp, "listening");
  const discoveryPort = udp.address().port;
  await new Promise((resolve) => udp.close(resolve));
  const local = { url: "http://127.0.0.1:" + port };
  async function start(extra = []) {
    const child = spawn(
      binary,
      [
        "--name",
        "Upstream fixture",
        "--keystore",
        join(dir, "relay/device"),
        "--password",
        "temporary",
        "--post-office",
        "--port",
        "0",
        "--discovery-port",
        String(discoveryPort),
        "--office-http-port",
        String(port),
        "--office-http-grants",
        grants,
        ...extra,
      ],
      { stdio: ["ignore", "ignore", "inherit"] },
    );
    children.set(child, once(child, "exit"));
    const identity = await awaitValue(async () => {
      assert.equal(child.exitCode, null, "Native relay exited during startup");
      try {
        const res = await fetch(local.url + "/v1/identity", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ client: "00".repeat(32) }),
          signal: AbortSignal.timeout(1000),
        });
        return res.ok && (await res.json());
      } catch {
        return undefined;
      }
    }, "Native relay identity");
    local.key = identity.publicKey;
    return child;
  }
  await stop(await start());
  for (const key of [device, local.key]) {
    const granted = await call(
      "grant",
      { role: "bridge", device: key, mailbox },
      true,
    );
    assert.equal(granted.status, 200);
  }
  async function deposit() {
    const body = crypto.getRandomValues(new Uint8Array(540));
    const fields = new Uint8Array(108 + body.length);
    fields.set(bytes(mailbox, 32));
    fields.set(bytes(device, 32), 32);
    fields.set(body.subarray(0, 8), 64);
    new DataView(fields.buffer).setBigUint64(100, BigInt(body.length), true);
    fields.set(body, 108);
    const domain = text("mesh-talk-event-v1");
    const id = await digest(concat(domain, fields));
    const signature = new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        signing.privateKey,
        concat(domain, id),
      ),
    );
    const wire = concat(
      id,
      fields,
      Uint8Array.of(64, 0, 0, 0, 0, 0, 0, 0),
      signature,
    );
    const challenge = await call("challenge", { device, mailbox });
    assert.equal(challenge.status, 200);
    const { nonce } = await challenge.json();
    const proof = await officeRequestText(
      "deposit",
      account,
      device,
      mailbox,
      nonce,
      hex(await digest(wire)),
    );
    const operation = await call("deposit", {
      device,
      mailbox,
      nonce,
      event: hex(wire),
      signature: hex(
        new Uint8Array(
          await crypto.subtle.sign("Ed25519", signing.privateKey, text(proof)),
        ),
      ),
    });
    assert.equal(operation.status, 201);
    return hex(id);
  }
  const first = await deposit();
  const settings = join(dir, "upstream.json");
  const upstream = {
    url: endpoint.office,
    key: endpoint.key,
    account,
    mailbox,
    ca_der: join(dir, "ca.der"),
  };
  async function read() {
    const scope = { account, device, mailbox };
    const post = (action, body) =>
      fetch(local.url + "/v1/" + action, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ ...scope, ...body }),
        signal: AbortSignal.timeout(2000),
      });
    const challenge = await post("challenge", {});
    assert.equal(challenge.status, 200);
    const { nonce } = await challenge.json();
    const proof = await officeRequestText(
      "read",
      account,
      device,
      mailbox,
      nonce,
      "page-v1:0",
    );
    const signature = hex(
      new Uint8Array(
        await crypto.subtle.sign("Ed25519", signing.privateKey, text(proof)),
      ),
    );
    const result = await post("read", { after: 0, nonce, signature });
    assert.equal(result.status, 200);
    return result.json();
  }
  await writeFile(
    settings,
    JSON.stringify({ ...upstream, key: "55".repeat(32) }),
  );
  const beforePin = endpoint.requests;
  const wrongPin = await start(["--office-upstream", settings]);
  await awaitValue(
    () => endpoint.requests > beforePin,
    "Pinned office identity check",
  );
  assert.deepEqual((await read()).items, []);
  assert.equal(endpoint.requests, beforePin + 1);
  await stop(wrongPin);

  await writeFile(settings, JSON.stringify(upstream));
  const connector = await start(["--office-upstream", settings]);
  await awaitValue(async () => {
    const page = await read();
    return page.items[0]?.id === first;
  }, "Initial imported envelope");
  await awaitValue(() => endpoint.subscribed, "Native upstream WSS");
  const second = await deposit();
  const page = await awaitValue(async () => {
    const result = await read();
    return result.items.length === 2 && result;
  }, "Envelope imported after a Worker wake");
  assert.deepEqual(
    page.items.map((item) => item.id),
    [first, second],
  );
  await stop(connector);
  const resumedCursors = [];
  endpoint.trackRead = (cursor) => resumedCursors.push(cursor);
  endpoint.blockUpgrade = true;
  const third = await deposit();
  const reopened = await start(["--office-upstream", settings]);
  await awaitValue(
    () => resumedCursors.includes(2),
    "Persisted upstream cursor",
  );
  assert.equal(resumedCursors[0], 2);
  await awaitValue(async () => {
    const page = await read();
    return page.items[2]?.id === third;
  }, "HTTPS import with the socket blocked");
  const revoked = await call("revoke", { device: local.key }, true);
  assert.equal(revoked.status, 200);
  assert.equal(
    (await call("challenge", { device: local.key, mailbox })).status,
    403,
  );
  await deposit();
  assert.deepEqual(
    (await read()).items.map((item) => item.id),
    [first, second, third],
  );
  await stop(reopened);
  console.log(
    "Native upstream imported preexisting and newly committed Worker mail over WSS wakes and recovered through HTTPS from its committed cursor.",
  );
} finally {
  try {
    for (const child of children.keys()) await stop(child);
  } finally {
    for (const socket of sockets) socket.destroy();
    await Promise.all(
      servers.map((server) => new Promise((resolve) => server.close(resolve))),
    );
    await worker?.dispose();
    await rm(dir, { recursive: true, force: true });
  }
}
