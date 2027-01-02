import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { createServer } from "node:http";
import { mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join as pathJoin } from "node:path";
import { forwardNativeOfficeRequest, remainingSetupWindow } from "../../scripts/validation/pwa-native-office-fixture.mjs";
import {
  officeModules,
  startOfficeRuntime,
} from "../../scripts/validation/pwa-office-fixture.mjs";
import { once } from "node:events";
import test from "node:test";
import {
  bridge as runBridge,
  transfer,
  bridgeWork,
  watchSocket,
} from "../../scripts/validation/pwa-bridge-fixture.mjs";
import { build } from "esbuild";
import { isoCBOR } from "@simplewebauthn/server/helpers";
import { sendNodeOfficeFrame } from "./node-socket-output.mjs";
import { openOfficeStorage } from "./node-office-storage.mjs";
import { OfficeUsage } from "./usage.mjs";
import { transitNetwork } from "./transit.mjs";
import { Availability, DirectoryInterests, PublicAnnouncements } from "./availability.mjs";
import { accountClass, office } from "./office-core.mjs";
import { checkBrowserOrigin } from "./live-check.mjs";
import { checks } from "./node-office-verifier.mjs";
import {
  bytes,
  digest,
  hex,
  join,
  officeRequestText,
  text,
} from "../../packages/web-protocol/envelope.js";

test("WASM checks the current writer and admits a new alert only for a fresh scoped bridge deposit", () => {
  const expiry = 1_800_000_000_000;
  const full = { n: 256, bytes: 256 };
  const room = { n: 0, bytes: 0 };
  for (const [account, bridge, phone, role] of [
    [true, true, true, "AccountBridge"],
    [false, true, true, "ScopedBridge"],
    [false, false, true, "AccountPhone"],
    [false, false, false, "Scoped"],
  ]) {
    const writer = checks.publicWriter(account, bridge, phone);
    assert.equal(writer, role);
    assert.equal(checks.publicPhoneWriter(writer), role === "AccountPhone" || role === "Scoped");
    assert.equal(checks.publicPhoneWriter("unknown"), false);
    const decide = (now, usage) => checks.publicDeposit(now, expiry, usage, 1, writer);
    assert.equal(decide(expiry - 1), "Reuse");
    assert.equal(decide(expiry - 1, full), "Reuse");
    assert.equal(decide(expiry), "CheckUsage");
    assert.equal(decide(expiry, full), "Full");
    assert.equal(decide(expiry, { n: 2 ** 32, bytes: 0 }), "Full");
    assert.equal(decide(expiry + 1, room), role === "ScopedBridge" ? "AppendAndNotify" : "Append");
  }
});

test("WASM visits use milliseconds and leases use seconds even at capacity", () => {
  const now = 10999;
  assert.equal(checks.presenceUpdate(now, 10, undefined, 0), "Reject");
  assert.equal(checks.presenceUpdate(now, 26, undefined, 0), "Reject");
  assert.equal(checks.presenceUpdate(now, 25, undefined, 256), "Full");
  assert.equal(checks.presenceUpdate(now, 24, 25, 256), "Keep");
  assert.equal(checks.presenceUpdate(now, 25, 25, 256), "Replace");
  const device = "a".repeat(64);
  const frame = { peer: "b".repeat(64), visit: "c".repeat(64), expires: now + 20000 };
  assert.ok(checks.liveVisitAllowed(device, frame, now));
  assert.ok(!checks.liveVisitAllowed(device, { ...frame, expires: now + 20001 }, now));
  assert.ok(!checks.liveVisitAllowed(device, { ...frame, peer: device }, now));
  assert.ok(!checks.liveVisitAllowed(device, { ...frame, visit: 42 }, now));
  assert.ok(!checks.liveSealedAllowed("fF"));
});

test("WASM phone route decisions preserve exact millisecond boundaries", () => {
  const start = 1_800_000_000_000;
  const expiry = start + 7 * 86_400_000;
  assert.equal(checks.retentionMs, expiry - start);
  assert.equal(checks.phoneRoute(start), "CheckCapacity");
  assert.equal(checks.phoneRoute(start, undefined, 0), "Add");
  assert.equal(checks.phoneRoute(expiry, expiry, 256), "Full");
  assert.equal(checks.phoneRoute(expiry, expiry, 2 ** 32), "Full");
  assert.equal(checks.phoneRoute(start + 3_600_000, expiry), "Keep");
  assert.equal(checks.phoneRoute(start + 3_600_001, expiry), "Renew");
  assert.equal(checks.phoneRoute(expiry, expiry, 255), "Add");
});

test("office entry points build without the PWA source tree", async () => {
  const { metafile } = await build({
    absWorkingDir: import.meta.dirname,
    entryPoints: [
      "worker.mjs",
      "server.mjs",
      "office-cli.mjs",
      "office-snapshot-cli.mjs",
      "live-check.mjs",
    ],
    bundle: true,
    packages: "external",
    external: ["*.wasm"],
    platform: "node",
    format: "esm",
    outdir: "unused",
    write: false,
    metafile: true,
  });
  for (const file of Object.keys(metafile.inputs))
    assert.doesNotMatch(file.replaceAll("\\", "/"), /(?:^|\/)site\/pwa\//);
});

test("operator CLI only provisions keys and cannot launch a second writer", async (t) => {
  const dir = await mkdtemp(pathJoin(tmpdir(), "office-key-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  const file = pathJoin(dir, "key.json");
  const run = (action) => promisify(execFile)(process.execPath,
    [pathJoin(import.meta.dirname, "office-cli.mjs"), action, file]);
  for (const action of ["watch", "bridge"])
    await assert.rejects(run(action), /Usage: node office-cli.mjs keygen KEY_FILE/);
  const { stdout } = await run("keygen");
  const original = await readFile(file, "utf8");
  assert.match(stdout.trim(), /^[0-9a-f]{64}$/);
  assert.equal(JSON.parse(original).publicKey, stdout.trim());
  await assert.rejects(run("keygen"), /EEXIST/);
  assert.ok((await readFile(file, "utf8")) === original);
});

test("native office proxy rebuilds HTTP framing and preserves browser origin checks", async (t) => {
  const origin = "https://phone.example.org";
  const received = [];
  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    received.push({
      method: req.method,
      headers: req.headers,
      body: Buffer.concat(chunks),
    });
    const allowed = !req.headers.origin || req.headers.origin === origin;
    res.writeHead(allowed ? 204 : 403).end();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  t.after(() => new Promise((done) => server.close(done)));
  const base = "http://127.0.0.1:" + server.address().port;
  const body = Buffer.from(JSON.stringify({ client: "01".repeat(32) }));
  const headers = {
    host: "localhost:443",
    connection: "keep-alive",
    "content-length": String(body.length),
    "content-type": "application/json",
  };
  const url = "/v1/identity";
  const forward = (method, headers, bytes = Buffer.alloc(0)) =>
    forwardNativeOfficeRequest(base, { method, url, headers }, bytes);
  assert.equal((await forward("POST", headers, body)).status, 204);
  assert.equal(received[0].headers.host, new URL(base).host);
  assert.equal(received[0].headers["content-length"], String(body.length));
  assert.equal(received[0].headers["content-type"], "application/json");
  assert.deepEqual(received[0].body, body);
  const foreign = { ...headers, origin: "https://untrusted.example.org" };
  assert.equal((await forward("POST", foreign, body)).status, 403);
  const preflight = {
    origin,
    "access-control-request-method": "POST",
    "access-control-request-headers": "content-type",
  };
  assert.equal((await forward("OPTIONS", preflight)).status, 204);
  assert.equal(received[2].method, "OPTIONS");
  for (const [key, value] of Object.entries(preflight))
    assert.equal(received[2].headers[key], value);
});

test("idle signed reads charge one durable attempt and no nonce rows", async (t) => {
  const storage = openOfficeStorage(":memory:");
  t.after(() => storage.close());
  let now = 1_800_000_000_000;
  t.mock.method(Date, "now", () => now);
  const Account = accountClass(class {
    constructor(ctx) { this.ctx = ctx; }
  }, checks);
  const open = () => new Account({ storage, getWebSockets: () => [] }, {});
  let box = open();
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const device = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const account = "ab".repeat(32), mailbox = "4d544633" + "cd".repeat(28);
  const scope = { account, device, mailbox };
  assert.equal((await box.handle("grant", { ...scope, role: "bridge" }))[0], 200);
  const signed = async () => {
    const [status, { nonce }] = await box.handle("challenge", scope);
    assert.equal(status, 200);
    const request = checks.officeRequestText("read", account, device, mailbox, nonce, "page-v1:0");
    const signature = await crypto.subtle.sign("Ed25519", signing.privateKey, text(request));
    return { ...scope, nonce, after: 0, signature: hex(new Uint8Array(signature)) };
  };
  const changes = () => storage.sql.exec("SELECT total_changes() AS n").one().n;
  const start = changes();
  for (let i = 0; i < 20; i++) {
    const proof = await signed();
    assert.deepEqual(await box.handle("read", proof), [200, { items: [], more: false }]);
    assert.equal((await box.handle("read", proof))[0], 403);
  }
  assert.equal(changes() - start, 20);
  const interrupted = await signed();
  box = open();
  // A lost proof never grants access or permanently disables an authorized bridge.
  assert.equal((await box.handle("read", interrupted))[0], 503);
  for (let i = 21; i < 60; i++)
    assert.equal((await box.handle("read", await signed()))[0], 200);
  box = open();
  assert.equal((await box.handle("challenge", scope))[0], 429);
  now += checks.challengeWindowMs;
  const before = changes();
  const expired = await signed();
  assert.equal(changes() - before, 1);
  now += checks.challengeLifetimeMs(0, 0);
  assert.equal((await box.handle("read", expired))[0], 403);
  const race = await signed();
  const results = await Promise.all([box.handle("read", race), box.handle("read", race)]);
  assert.deepEqual(results.map(([status]) => status).sort(), [200, 403]);
});

test("storage exhaustion pauses one pinned office and the phone reads its approved standby", async (t) => {
  const { officeListener, mailRequest, officeRetryDelay, OfficeUnavailable } =
    await import("../../pwa/src/office.ts");
  const pool = officeListener(() => {}, () => {});
  t.after(() => pool.reset());
  let now = Date.UTC(2026, 11, 29, 23, 59, 50);
  t.mock.method(Date, "now", () => now);
  const origin = "https://example.org";
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const device = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const account = "ab".repeat(32), mailbox = "4d544633" + "cb".repeat(28);
  const Account = accountClass(class {
    constructor(ctx) { this.ctx = ctx; }
  }, checks);
  let failure = Error("Exceeded allowed rows read or written in Durable Objects free tier.");
  const hosts = new Map();
  const requests = [];
  async function provision(url) {
    const issuer = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
    const key = hex(new Uint8Array(await crypto.subtle.exportKey("raw", issuer.publicKey)));
    const storage = openOfficeStorage(":memory:");
    t.after(() => storage.close());
    const env = {
      ACCOUNT_KEYS: account, PWA_ORIGIN: origin,
      NODE_SIGNING_PKCS8: hex(new Uint8Array(await crypto.subtle.exportKey("pkcs8", issuer.privateKey))),
      MAIL: { getByName(id) {
        assert.equal(id, account);
        if (url === primary.url && failure) throw failure;
        return box;
      } },
    };
    const box = new Account({ storage, getWebSockets: () => [] }, env);
    await box.handle("grant", { account, device, mailbox, role: "bridge" });
    hosts.set(url, env);
    return { url, key };
  }
  const primary = await provision("https://first.test");
  const backup = await provision("https://second.test");
  const fetchOffice = (url, init, source = origin) => {
    const request = new Request(url, { ...init, headers: { ...init.headers, Origin: source } });
    return office.fetch(request, hosts.get(new URL(url).origin), checks);
  };
  const probe = { method: "POST", body: JSON.stringify({ account, device, mailbox }) };
  const path = primary.url + "/v1/challenge";
  const preflight = await fetchOffice(path, { method: "OPTIONS" });
  assert.equal(preflight.status, 204);
  assert.equal(preflight.headers.get("Access-Control-Max-Age"), "600");
  assert.equal((await fetchOffice(path, probe, "https://other.test")).status, 403);
  assert.equal((await fetchOffice(path, { ...probe, body: JSON.stringify({ account: "11".repeat(32) }) })).status, 403);
  const exhausted = await fetchOffice(path, probe);
  assert.equal(exhausted.status, 503);
  assert.equal(exhausted.headers.get("Access-Control-Allow-Origin"), origin);
  assert.match(exhausted.headers.get("Access-Control-Expose-Headers"), /Retry-After, Mesh-Talk-Unavailable/);
  assert.equal(exhausted.headers.get("Retry-After"), "10");
  assert.equal(exhausted.headers.get("Cache-Control"), "no-store");
  assert.deepEqual(await exhausted.json(), {});
  for (const operation of ["read", "written"]) {
    failure = Error("Actor initialization failed", {
      cause: Error("Exceeded allowed rows " + operation + " in Durable Objects free tier."),
    });
    const cold = await fetchOffice(path, probe);
    assert.equal(cold.status, 503);
    assert.equal(cold.headers.get("Mesh-Talk-Unavailable"), "storage-quota");
    assert.equal(cold.headers.get("Retry-After"), "10");
  }
  let depositStatus;
  t.mock.method(globalThis, "fetch", async (url, init) => {
    requests.push(url.origin + url.pathname);
    if (depositStatus && url.pathname === "/v1/deposit")
      return new Response("{}", {status: depositStatus});
    return fetchOffice(url, init);
  });
  const read = route => mailRequest(route, { signing }, account, mailbox, "read", 0);
  const approved = [primary, backup];
  await assert.rejects(read(primary), OfficeUnavailable);
  assert.equal(officeRetryDelay(primary), 10_000);
  assert.equal(officeRetryDelay({ ...primary, key: backup.key }), 0);
  assert.equal(officeRetryDelay({ ...primary, url: backup.url }), 0);
  for (let i = 0; i < 10; i++) await assert.rejects(read(primary), OfficeUnavailable);
  assert.deepEqual(requests, [primary.url + "/v1/identity", path]);
  assert.equal(pool.rank(approved)[0], backup);
  assert.deepEqual(await read(pool.rank(approved)[0]), { items: [], more: false });
  now += 10_000;
  failure = null;
  assert.equal(pool.rank(approved)[0], primary);
  assert.deepEqual(await read(primary), { items: [], more: false });
  // A full mailbox can accept reads. Only a temporary refusal allows
  // another approved route, never an access denial or a retired ID.
  const submit = () => mailRequest(primary, { signing }, account, mailbox, "deposit", new Uint8Array(64));
  for (depositStatus of [507, 403, 410]) {
    await assert.rejects(submit(), e =>
      e.status === depositStatus && (e instanceof OfficeUnavailable) === (depositStatus === 507));
    assert.equal(officeRetryDelay(primary), 0);
    assert.deepEqual(await read(primary), { items: [], more: false });
  }
  failure = Error("unrelated failure");
  await assert.rejects(fetchOffice(path, probe), /unrelated failure/);
  failure = Error("Exceeded allowed rows written in mailbox");
  await assert.rejects(fetchOffice(path, probe), /in mailbox/);
});

test("capacity rejections cost attempts and stale rate slots are reclaimed on demand", async (t) => {
  const { AccountChallenges } = await import("./challenges.mjs");
  const storage = openOfficeStorage(":memory:");
  t.after(() => storage.close());
  const Account = accountClass(class {
    constructor(ctx) { this.ctx = ctx; }
  }, checks);
  const box = new Account({ storage, getWebSockets: () => [] }, {});
  const { sql } = storage, now = Date.now(), window = Math.floor(now / checks.challengeWindowMs);
  const scope = { device: "cd".repeat(32), mailbox: "4d544633" + "ab".repeat(28) };
  const pending = box.challenges;
  for (let i = 0; i < 16; i++) assert.ok(pending.issue(scope, now));
  for (let i = 16; i < 60; i++) assert.equal(pending.issue(scope, now), undefined);
  pending.invalidate();
  assert.equal(pending.issue(scope, now), undefined);
  for (let i = 1; i < 256; i++)
    sql.exec("INSERT INTO rate VALUES(?,?,1)", i.toString(16).padStart(64, "0"), window);
  const next = { ...scope, device: "ef".repeat(32) };
  assert.equal(pending.issue(next, now), undefined);
  const later = now + checks.challengeWindowMs;
  const nonce = pending.issue(next, later);
  assert.ok(nonce);
  assert.equal(sql.exec("SELECT COUNT(*) AS n FROM rate").one().n, 1);
  assert.equal(pending.consume({ ...scope, nonce }, later), 403);
  assert.equal(pending.consume({ ...next, nonce }, later), 200);
  // An outstanding legacy SQL challenge must not revive after a rollback.
  sql.exec("INSERT INTO challenge VALUES(?,?,?)", next.mailbox + "/" + nonce, next.device, later + 1000);
  new AccountChallenges(sql, checks);
  assert.equal(sql.exec("SELECT COUNT(*) AS n FROM challenge").one().n, 0);
});

test("socket challenge reservations bound durable writes and never refund attempts on eviction", async (t) => {
  const { AccountChallenges } = await import("./challenges.mjs");
  const storage = openOfficeStorage(":memory:");
  t.after(() => storage.close());
  const { sql } = storage;
  sql.exec(
    "CREATE TABLE challenge(nonce TEXT); CREATE TABLE rate(device TEXT PRIMARY KEY, window INTEGER, attempts INTEGER);",
  );
  const scope = { device: "cd".repeat(32), mailbox: "4d544633" + "ab".repeat(28) };
  const changes = () => sql.exec("SELECT total_changes() AS n").one().n;
  const now = 1_800_000_000_000;
  let writer = new AccountChallenges(sql, checks);
  function take(socket = true, time = now) {
    const nonce = writer.issue(scope, time, socket);
    assert.ok(nonce);
    assert.equal(writer.consume({ ...scope, nonce }, time), 200);
    assert.equal(writer.consume({ ...scope, nonce }, time), 403);
  }
  const start = changes();
  for (let i = 0; i < 20; i++) take();
  assert.equal(changes() - start, 5);
  take();
  take(false);
  assert.equal(changes() - start, 6);
  writer = new AccountChallenges(sql, checks);
  // The two unused attempts from the previous writer are already charged.
  for (let i = 24; i < 60; i++) take(i % 2 === 0);
  assert.equal(writer.issue(scope, now, true), undefined);
  assert.equal(writer.issue(scope, now), undefined);
  const next = now + checks.challengeWindowMs;
  await t.test("enrollment separates setup and replica bursts only inside one window", () => {
    const ready = next - 2500;
    assert.equal(writer.issue(scope, ready), undefined);
    assert.equal(ready + remainingSetupWindow(now, ready), next);
    assert.equal(remainingSetupWindow(now, next), 0);
    assert.equal(remainingSetupWindow(now, next + 1), 0);
  });
  for (let i = 0; i < 60; i++) take(true, next);
  assert.equal(writer.issue(scope, next), undefined);
  for (let i = 0; i < 16; i++)
    assert.ok(writer.issue(scope, next + checks.challengeWindowMs, true));
  for (let i = 16; i < 60; i++)
    assert.equal(writer.issue(scope, next + checks.challengeWindowMs, true), undefined);
  writer.invalidate();
  assert.equal(writer.issue(scope, next + checks.challengeWindowMs, true), undefined);
});

test("only a verified inventory stream grows its reservation within one shared rate window", async (t) => {
  const { AccountChallenges } = await import("./challenges.mjs");
  const storage = openOfficeStorage(":memory:");
  t.after(() => storage.close());
  const { sql } = storage;
  sql.exec("CREATE TABLE challenge(nonce TEXT); CREATE TABLE rate(device TEXT PRIMARY KEY, window INTEGER, attempts INTEGER);");
  const scope = { device: "cd".repeat(32), mailbox: "4d544633" + "ab".repeat(28) };
  const changes = () => sql.exec("SELECT total_changes() AS n").one().n;
  const charged = () => sql.exec("SELECT attempts FROM rate").one().attempts;
  let writer = new AccountChallenges(sql, checks);
  let now = 1_800_000_000_000;
  function take(channel = "inventory") {
    const nonce = writer.issue(scope, now, channel);
    assert.ok(nonce);
    assert.equal(writer.consume({ ...scope, nonce }, now), 200);
    assert.equal(writer.consume({ ...scope, nonce }, now), 403);
  }
  const start = changes();
  for (let i = 0; i < 20; i++) take();
  assert.equal(changes() - start, 3);
  for (let i = 20; i < 60; i++) take();
  assert.equal(changes() - start, 8);
  for (const channel of [false, "mail", "inventory"])
    assert.equal(writer.issue(scope, now, channel), undefined);
  now += checks.challengeWindowMs;
  take();
  assert.equal(charged(), 4);
  for (let i = 0; i < 3; i++) take(false);
  take();
  assert.equal(charged(), 12);
  writer = new AccountChallenges(sql, checks);
  take();
  assert.equal(charged(), 13, "eviction loses unused capacity and proof history");
  writer.invalidate();
  take();
  assert.equal(charged(), 14);
  take();
  assert.equal(charged(), 22, "a fresh consumed inventory proof restores batching");
  now += checks.challengeWindowMs;
  for (let i = 0; i < 5; i++) assert.ok(writer.issue(scope, now, "inventory"));
  assert.equal(charged(), 8, "unconsumed challenges cannot enlarge a reservation");
  now += checks.challengeWindowMs;
  // In the worst cold-writer case only the first block wastes three slots.
  for (let i = 0; i < 57; i++) {
    writer = new AccountChallenges(sql, checks);
    take();
  }
  assert.equal(charged(), 60);
  assert.equal(writer.issue(scope, now, "inventory"), undefined);
  assert.equal(writer.issue(scope, now), undefined);
});

test("office activity uses fixed counters and emits only on a completed operation", () => {
  const usage = new OfficeUsage(0);
  for (const action of ["challenge", "presence-bridge", "read", "deposit", "private-input"])
    assert.equal(usage.record(action, "inventory", 200, 299999), undefined);
  assert.deepEqual(usage.record("directory", null, 429, 300000), {
    operation: "office_usage", seconds: 300, challenges: 1, reads: 1, deposits: 1,
    presence: 2, other: 1, socket: 5, limited: 1, unavailable: 0,
    accepted: 0, reused: 1, denied: 0, full: 0, rowLimit: 0, byteLimit: 0, evicted: 0, retired: 0,
  });
  assert.equal(usage.record("read", "mail", 503, 300010), undefined);
  usage.mailFull(true);
  usage.mailFull(false);
  usage.mailEvicted(2);
  for (const status of [201, 200, 403, 507, 410])
    assert.equal(usage.record("deposit", "mail", status, 300100), undefined);
  const next = usage.record("challenge", null, 200, 999000);
  assert.equal(next.unavailable, 1);
  assert.equal(next.limited, 0);
  assert.equal(next.deposits, 5);
  assert.equal(next.evicted, 2);
  assert.equal(next.retired, 1);
  assert.equal(next.rowLimit, 1);
  assert.equal(next.byteLimit, 1);
  for (const outcome of ["accepted", "reused", "denied", "full"])
    assert.equal(next[outcome], 1);
  assert.equal(usage.record("directory", null, 507, 1299000).full, 0);
});

test("ordinary office HTTPS requires only a timeout signal", async (t) => {
  const { checkOffice } = await import("../../packages/web-protocol/office-request.js");
  const issuer = await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ]);
  const key = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", issuer.publicKey)),
  );
  t.mock.method(AbortSignal, "any", () => {
    assert.fail("An ordinary HTTPS request has no parent signal to combine");
  });
  t.mock.method(globalThis, "fetch", async (_url, request) => {
    const { client } = JSON.parse(request.body);
    const signature = await crypto.subtle.sign(
      "Ed25519",
      issuer.privateKey,
      text("mesh-talk-public-office-identity-v1\n" + client),
    );
    return Response.json({
      accountAccess: true,
      signature: hex(new Uint8Array(signature)),
    });
  });
  assert.equal(await checkOffice({ url: "https://office.test", key }), true);
});

test("phone metadata cannot cross socket scope or use a bridge", async () => {
  const { webSocketMessage } = accountClass(class {}, checks).prototype;
  const account = "ab".repeat(32), device = "cd".repeat(32), mailbox = "de".repeat(32);
  const base = ["account/" + account, "device/" + device];
  for (const action of ["directory", "presence"]) {
    for (const tags of [
      [...base, "mail/" + mailbox],
      [...base, "inventory"],
      [...base, "phone", "mail/" + "ff".repeat(32)],
    ]) {
      let closed, dispatched = false;
      await webSocketMessage.call({
        config: { ACCOUNT_KEYS: account },
        busy: new Set(),
        ctx: { getTags: () => tags },
        handle() { dispatched = true; },
      }, { close(code) { closed = code; } }, JSON.stringify({
        id: 1, action, body: { account, device, mailbox },
      }));
      assert.equal(closed, 1008);
      assert.equal(dispatched, false);
    }
  }
});

test("a socket challenge must stay in scope and prove the pinned key on every request", async (t) => {
  const { webSocketMessage } = accountClass(class {}, checks).prototype;
  const { attachOfficeSession, mailRequest } = await import("../../packages/web-protocol/office-request.js");
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const device = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const route = { url: "https://office.test", key: device };
  const account = "ab".repeat(32), mailbox = "4d544633" + "cd".repeat(28);
  const scope = { account, device, mailbox };
  const tags = ["account/" + account, "device/" + device, "phone", "mail/" + mailbox];
  for (const change of [{ account: device }, { device: account }, { mailbox: account }, { client: "" }]) {
    let closed, dispatched = false;
    await webSocketMessage.call({
      config: { ACCOUNT_KEYS: [account, device].join(",") },
      busy: new Set(), ctx: { getTags: () => tags },
      handle() { dispatched = true; },
    }, { close(code) { closed = code; } }, JSON.stringify({
      id: 1, action: "challenge", body: { ...scope, client: account, ...change },
    }));
    assert.equal(closed, 1008);
    assert.equal(dispatched, false);
  }
  const lifetime = new AbortController();
  t.after(() => lifetime.abort());
  t.mock.method(globalThis, "fetch", async () => assert.fail("no fallback after a sent frame"));
  const calls = [];
  let previous;
  const receive = attachOfficeSession(route, { ...scope, socketProof: 1 }, {
    readyState: 1,
    send(data) {
      const { id, action, body } = JSON.parse(data);
      calls.push(action);
      if (action === "read") return receive(JSON.stringify({ id, status: 200, value: { items: [], more: false } }));
      crypto.subtle.sign("Ed25519", signing.privateKey, text("mesh-talk-public-office-identity-v1\n" + body.client))
        .then(bytes => {
          previous ??= hex(new Uint8Array(bytes));
          receive(JSON.stringify({ id, status: 200, value: { signature: previous, nonce: "cd".repeat(32) } }));
        });
    },
  }, lifetime.signal, () => lifetime.abort());
  const read = () => mailRequest(route, { signing }, account, mailbox, "read", 0);
  assert.deepEqual(await read(), { items: [], more: false });
  await assert.rejects(read(), /identity changed/);
  assert.deepEqual(calls, ["challenge", "read", "challenge"]);
});

test("paired phone renewals share one negotiated socket and cancel before dispatch", async (t) => {
  const { attachOfficeSession, mailRequest } =
    await import("../../packages/web-protocol/office-request.js");
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const key = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const route = { key, url: "https://office.test" };
  const scope = {
    account: "ab".repeat(32),
    device: key,
    mailbox: "4d544633" + "cd".repeat(28),
  };
  const lifetime = new AbortController();
  t.after(() => lifetime.abort());
  const frames = [],
    sent = Array.from({ length: 5 }, () => Promise.withResolvers());
  const http = t.mock.method(globalThis, "fetch", async () => {
    throw Error("unexpected fallback");
  });
  const receive = attachOfficeSession(
    route,
    { ...scope, socketProof: 1 },
    {
      readyState: 1,
      send(data) {
        frames.push(JSON.parse(data));
        sent[frames.length - 1].resolve();
      },
    },
    lifetime.signal,
    () => lifetime.abort(),
  );
  const renew = (action, signal = AbortSignal.timeout(3000), beforeRequest) =>
    mailRequest(
      { ...route, signal, availabilityOnly: action === "directory", beforeRequest },
      { signing },
      scope.account,
      scope.mailbox,
      action,
      "{}",
    );
  async function reply(frame) {
    const { id, action, body } = frame;
    const value = {};
    if (action === "challenge") {
      const sig = await crypto.subtle.sign(
        "Ed25519",
        signing.privateKey,
        text("mesh-talk-public-office-identity-v1\n" + body.client),
      );
      Object.assign(value, {
        signature: hex(new Uint8Array(sig)),
        nonce: "de".repeat(32),
        directory: 1,
        phoneSocket: 1,
        accountAccess: true,
        availability: 1,
      });
    }
    receive(JSON.stringify({ id, status: 200, value }));
  }
  const started = Promise.withResolvers();
  const first = renew("presence");
  await sent[0].promise;
  const pair = Promise.all([first, renew("directory", undefined, started.resolve)]);
  await started.promise;
  assert.equal(frames.length, 1);
  for (let i = 0; i < 4; i++) {
    await Promise.race([sent[i].promise, pair]);
    assert.equal(frames.length, i + 1);
    await reply(frames[i]);
  }
  await pair;
  assert.deepEqual(frames.map((f) => f.action).sort(), [
    "challenge",
    "challenge",
    "directory",
    "presence",
  ]);
  const held = renew("presence");
  await sent[4].promise;
  const controller = new AbortController();
  const waiting = Promise.withResolvers();
  const queued = renew("directory", controller.signal, waiting.resolve);
  await waiting.promise;
  controller.abort();
  await assert.rejects(queued, { name: "AbortError" });
  assert.ok(!lifetime.signal.aborted);
  const last = Promise.withResolvers();
  const stale = renew("directory", undefined, last.resolve);
  await last.promise;
  lifetime.abort();
  await Promise.all([held, stale].map((p) => assert.rejects(p, /Cannot verify HTTPS/)));
  assert.equal(frames.length, 5);
  assert.equal(http.mock.callCount(), 0);
});

test("phone socket capability preserves HTTPS fallback and the caller deadline", async (t) => {
  const { attachOfficeSession, mailRequest } =
    await import("../../packages/web-protocol/office-request.js");
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const key = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const route = { url: "https://office.test", key };
  const account = "ab".repeat(32), mailbox = "cd".repeat(32);
  const session = new AbortController();
  t.after(() => session.abort());
  let advertised = 0, http = 0, frames = 0;
  t.mock.method(globalThis, "fetch", async (url, init) => {
    if (url.pathname === "/v1/identity") {
      const { client } = JSON.parse(init.body);
      const signature = await crypto.subtle.sign("Ed25519", signing.privateKey,
        text("mesh-talk-public-office-identity-v1\n" + client));
      return Response.json({ signature: hex(new Uint8Array(signature)) });
    }
    if (url.pathname === "/v1/challenge")
      return Response.json({ directory: 1, phoneSocket: advertised, nonce: "cc".repeat(32) });
    assert.equal(url.pathname, "/v1/directory");
    http++;
    return Response.json({ revision: 1 });
  });
  const sent = Promise.withResolvers();
  const handle = attachOfficeSession(route, { account, mailbox, device: key }, {
    readyState: 1,
    send(frame) {
      const { action, id } = JSON.parse(frame);
      assert.equal(action, "directory");
      if (++frames === 1)
        handle(JSON.stringify({ id, status: 200, value: { revision: 2 } }));
      else sent.resolve();
    },
  }, session.signal, () => session.abort());
  const read = (signal, box = mailbox) => mailRequest({ ...route, signal }, { signing },
    account, box, "directory", '{"revision":0}');
  const first = new AbortController();
  assert.equal((await read(first.signal)).revision, 1);
  advertised = 1;
  assert.equal((await read(first.signal, "de".repeat(32))).revision, 1);
  assert.equal((await read(first.signal)).revision, 2);
  first.abort();
  assert.equal(session.signal.aborted, false);
  const deadline = new AbortController();
  const pending = read(deadline.signal);
  await sent.promise;
  assert.equal((await read()).revision, 1);
  deadline.abort();
  await assert.rejects(pending, /Cannot verify HTTPS/);
  assert.equal(session.signal.aborted, true);
  assert.equal(frames, 2);
  assert.equal(http, 3);
});

async function liveSocketFixture(t) {
  const api = await import("../../packages/web-protocol/office-request.js");
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const key = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const route = { url: "https://office.test", key };
  const account = "ab".repeat(32), mailbox = "cd".repeat(32);
  const sender = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const peer = hex(new Uint8Array(await crypto.subtle.exportKey("raw", sender.publicKey)));
  const visit = "12".repeat(32);
  t.mock.method(globalThis, "fetch", async (url, init) => {
    if (url.pathname === "/v1/identity") {
      const { client } = JSON.parse(init.body);
      const signature = await crypto.subtle.sign("Ed25519", signing.privateKey,
        text("mesh-talk-public-office-identity-v1\n" + client));
      return Response.json({ signature: hex(new Uint8Array(signature)) });
    }
    assert.equal(url.pathname, "/v1/challenge");
    return Response.json({ live: 1, nonce: "cc".repeat(32) });
  });
  function connect() {
    const socket = new AbortController();
    t.after(() => socket.abort());
    let sent = Promise.withResolvers();
    const receive = t.mock.fn();
    const frame = api.attachOfficeSession(route, { account, mailbox, device: key }, {
      readyState: 1,
      send(data) {
        const { id, body } = JSON.parse(data);
        const frame = JSON.parse(body.packet);
        // A receiver one second behind must accept the signed visit.
        assert.ok(checks.liveVisitAllowed(key, frame, Date.now() - 1000));
        sent.resolve(id);
      },
    }, socket.signal, () => socket.abort());
    return {
      socket, frame, receive,
      get sent() { return sent.promise; },
      acknowledge(id) {
        sent = Promise.withResolvers();
        frame(JSON.stringify({ id, status: 200, value: { listening: true } }));
      },
      requestRelay(signal) {
        return api.liveRequest(route, { signing }, account, mailbox, peer, visit, "turn", signal);
      },
      async grantRelay({ expires, urls, id, token = visit } = {}) {
        const fingerprint = hex((await digest(join(text("mesh-talk-id-v1"), bytes(key, 32)))).slice(0, 16));
        const servers = JSON.stringify([{
          username: (expires ?? Math.floor(Date.now() / 1000) + 300) + ":" + (id ?? fingerprint),
          credential: "A".repeat(27) + "=",
          urls: urls ?? ["turn:relay.test:3478?transport=udp"],
        }]);
        const signature = await crypto.subtle.sign("Ed25519", signing.privateKey,
          text(["mesh-talk-live-turn-v1", "cc".repeat(32), token, servers].join("\n")));
        const idValue = await sent.promise;
        sent = Promise.withResolvers();
        await frame(JSON.stringify({ id: idValue, status: 200,
          value: { servers, signature: hex(new Uint8Array(signature)) } }));
      },
      listen(signal, token = visit) {
        return api.liveRequest(route, { signing }, account, mailbox, peer, token,
          receive, signal);
      },
      async signedFrame(token = visit) {
        const packet = JSON.stringify({
          peer: key, visit: token, expires: Date.now() + 20000, sealed: "42",
        });
        const live = await api.mailProof(route, { signing: sender }, account, mailbox,
          "live", packet);
        return JSON.stringify({ live });
      },
    };
  }
  return connect;
}

test("TURN grants bind the office, device, setup visit and deadline", async (t) => {
  const connect = await liveSocketFixture(t);
  const link = connect();
  for (const invalid of [
    { token: "55".repeat(32) },
    { expires: Math.floor(Date.now() / 1000) - 1 },
    { expires: Math.floor(Date.now() / 1000) + 86400 },
    { id: "00".repeat(16) },
    { urls: ["https://relay.test"] },
    { urls: ["turn:relay.test", "turn:user@relay.test"] },
  ]) {
    const rejected = assert.rejects(link.requestRelay(), /Invalid relay/);
    await link.grantRelay(invalid);
    await rejected;
  }
  const approved = link.requestRelay();
  await link.grantRelay();
  assert.deepEqual(JSON.parse(await approved).urls, ["turn:relay.test:3478?transport=udp"]);
  const controller = new AbortController();
  const cancelled = assert.rejects(link.requestRelay(controller.signal));
  await link.sent;
  controller.abort();
  await cancelled;
  assert.ok(link.socket.signal.aborted);
  assert.equal(link.receive.mock.callCount(), 0);
});

test("live visit cancellation retires an unacknowledged request immediately", async (t) => {
  const connect = await liveSocketFixture(t);
  const link = connect();
  const call = new AbortController();
  const waiting = link.listen(call.signal);
  const id = await link.sent;
  call.abort();
  const retired = link.socket.signal.aborted;
  link.acknowledge(id);
  await assert.rejects(waiting);
  assert.ok(retired, "stop must not wait for a late acknowledgement");
});

test("live visit cancellation discards late frames without failing the shared socket", async (t) => {
  const connect = await liveSocketFixture(t);
  const link = connect();
  const call = new AbortController();
  const waiting = link.listen(call.signal);
  link.acknowledge(await link.sent);
  await waiting;
  call.abort();
  await link.frame(JSON.stringify({ live: {} }));
  assert.equal(link.socket.signal.aborted, false);
});

test("live visit cancellation during verification cannot retire the next call", async (t) => {
  const connect = await liveSocketFixture(t);
  const link = connect();
  const call = new AbortController();
  const waiting = link.listen(call.signal);
  link.acknowledge(await link.sent);
  await waiting;
  // The signed frame has consumed its permit, but verification is asynchronous.
  const verifying = link.frame(await link.signedFrame());
  call.abort();
  await verifying;
  assert.equal(link.receive.mock.callCount(), 0);
  assert.equal(link.socket.signal.aborted, false);
  const next = "23".repeat(32);
  const listening = link.listen(undefined, next);
  link.acknowledge(await link.sent);
  await listening;
  const frame = await link.signedFrame(next);
  await link.frame(frame);
  await link.frame(frame);
  assert.equal(link.receive.mock.callCount(), 1);
  assert.deepEqual(link.receive.mock.calls[0].arguments[0], Uint8Array.of(0x42));
});

test("a new live visit fences an earlier signature still being checked", async (t) => {
  const connect = await liveSocketFixture(t);
  const link = connect();
  const waiting = link.listen();
  link.acknowledge(await link.sent);
  await waiting;
  const old = await link.signedFrame();
  const entered = Promise.withResolvers(), release = Promise.withResolvers();
  const verify = crypto.subtle.verify.bind(crypto.subtle);
  t.mock.method(crypto.subtle, "verify", async (...args) => {
    entered.resolve();
    await release.promise;
    return verify(...args);
  }, { times: 1 });
  const checking = link.frame(old);
  await entered.promise;
  const next = "34".repeat(32);
  const listening = link.listen(undefined, next);
  link.acknowledge(await link.sent);
  await listening;
  release.resolve();
  await checking;
  assert.equal(link.receive.mock.callCount(), 0);
  await link.frame(await link.signedFrame(next));
  assert.equal(link.receive.mock.callCount(), 1);
  assert.equal(link.socket.signal.aborted, false);
});

test("superseded office sessions release pending requests before a late reply", async (t) => {
  const connect = await liveSocketFixture(t);
  const old = connect();
  const waiting = old.listen();
  const id = await old.sent;
  const current = connect();
  const retired = old.socket.signal.aborted;
  old.acknowledge(id);
  await assert.rejects(waiting);
  assert.ok(retired);
  const listening = current.listen();
  current.acknowledge(await current.sent);
  await listening;
  assert.equal(current.socket.signal.aborted, false);
});

// Exercise the real Node entry on an ephemeral loopback port. Each run must
// finish before the next process opens the same private SQLite directory.
async function withNodeOffice(dir, run) {
  const { spawn } = await import("node:child_process");
  const child = spawn(
    process.execPath,
    [
      "--input-type=module",
      "--eval",
      `import { server } from "./server.mjs";
    server.once("listening", () => process.send(server.address().port));`,
      "server.mjs",
      pathJoin(dir, "settings.json"),
      pathJoin(dir, "host"),
      "0",
    ],
    {
      cwd: import.meta.dirname,
      stdio: ["ignore", "ignore", "inherit", "ipc"],
    },
  );
  const exited = once(child, "exit");
  async function stop(signal) {
    child.kill(signal);
    await exited;
  }
  try {
    const [port] = await Promise.race([
      once(child, "message", { signal: AbortSignal.timeout(10000) }),
      exited.then(() => {
        throw Error("Node office exited before listening");
      }),
    ]);
    assert.ok(Number.isInteger(port) && port > 0);
    await run({
      socketOrigin: "ws://127.0.0.1:" + port,
      stop,
      dispatchFetch(url, init) {
        return fetch("http://127.0.0.1:" + port + new URL(url).pathname, init);
      },
    });
  } finally {
    await stop();
  }
}

test("office migration pauses expiry only for the selected account", async () => {
  const directory = await mkdtemp(pathJoin(tmpdir(), "mesh-office-alarm-"));
  const Account = accountClass(
    class {
      constructor(ctx) {
        this.ctx = ctx;
      }
    },
    checks,
  );
  try {
    for (const id of ["moving", "other"]) {
      const storage = openOfficeStorage(pathJoin(directory, id + ".sqlite"));
      try {
        const office = new Account(
          { storage, id: { equals: (selected) => selected === id } },
          {
            OFFICE_MIGRATION_ACCOUNT: "moving",
            MAIL: { idFromName: (name) => name },
          },
        );
        if (id === "other") {
          const plan = (query) => storage.sql.exec("EXPLAIN QUERY PLAN " + query, 0)
            .toArray().map(row => row.detail).join(" ");
          assert.match(plan("DELETE FROM mail WHERE expires<=?"), /USING .*mail_expiry/);
          assert.match(plan("SELECT MIN(expires) FROM mail WHERE expires>?"), /USING .*mail_expiry/);
        }
        storage.sql.exec(
          "INSERT INTO mail(mailbox,id,wire,expires) VALUES('','',X'01',1)",
        );
        await office.alarm();
        assert.equal(
          storage.sql.exec("SELECT COUNT(*) AS n FROM mail").one().n,
          id === "moving" ? 1 : 0,
        );
      } finally {
        storage.close();
      }
    }
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test("development PWA requires its exact origin on the production office", async () => {
  const origin = "https://dev.example.org";
  const host = "https://office.example.org";
  const probe = (trusted) => (url, init) =>
    office.fetch(new Request(url, init), { PWA_ORIGIN: trusted }, checks);
  await checkBrowserOrigin(origin + "/mesh-talk/pwa/", host, probe(origin));
  const release = "https://app.example.org";
  const pair = origin + "," + release;
  for (const site of [origin, release]) {
    await checkBrowserOrigin(site, host, probe(pair));
    const denied = await probe(pair)(host + "/v1/grant", {
      method: "POST", headers: { Origin: site },
    });
    assert.equal(denied.status, 403);
    assert.equal(denied.headers.get("Access-Control-Allow-Origin"), site);
  }
  for (const bad of ["*", "null", "", origin, release + "/", "http://app.example.org",
    "https://*.example.org", "https://name@app.example.org", "https://x.example.org/path"]) {
    const r = await probe(origin + "," + bad)(host + "/v1/identity", {
      method: "OPTIONS", headers: { Origin: origin },
    });
    assert.equal(r.status, 403, bad);
  }
  const account = "55".repeat(32);
  const headers = {
    Upgrade: "websocket",
    "Sec-WebSocket-Protocol": "mt-mail-v2, " + Buffer.from(JSON.stringify({
      account, packet: '{"subscribe":true}',
    })).toString("base64url"),
  };
  for (const site of [origin, release, origin + ".invalid", "null", ""]) {
    const result = await office.fetch(new Request(host + "/v1/events", {
      headers: { ...headers, Origin: site },
    }), {
      PWA_ORIGIN: pair, ACCOUNT_KEYS: account,
      MAIL: { getByName: () => ({ fetch: () => new Response(null, { status: 204 }) }) },
    }, checks);
    assert.equal(result.status, [origin, release].includes(site) ? 204 : 403);
  }
  await assert.rejects(
    checkBrowserOrigin(origin, host, probe("https://other.example.org")),
    assert.AssertionError,
  );
  await assert.rejects(
    checkBrowserOrigin(origin, host, (url, init) =>
      probe(origin)(url, { ...init, headers: { ...init.headers, Origin: origin } }),
    ),
    assert.AssertionError,
  );
});

test("custody survives process replacement, retries and account revocation", async () => {
  const publicProfile = process.env.PWA_TEST_NATIVE_PUBLIC === "1";
  if (publicProfile)
    assert.ok(process.env.MESH_TALK_NODE, "Public custody needs MESH_TALK_NODE");
  const dir = await mkdtemp(pathJoin(tmpdir(), "mesh-office-"));
  let device = await crypto.subtle.generateKey("Ed25519", false, [
    "sign",
    "verify",
  ]);
  const nodeKeys = await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ]);
  const nodePkcs8 = hex(
    new Uint8Array(await crypto.subtle.exportKey("pkcs8", nodeKeys.privateKey)),
  );
  let pub = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", device.publicKey)),
  );
  const roots = [1, 2, 3, 4, 5].map((n) => n.toString().padStart(64, "0"));
  const quotaKeys = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
  roots[2] = hex(new Uint8Array(await crypto.subtle.exportKey("raw", quotaKeys.publicKey)));
  const owner = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", nodeKeys.publicKey)),
  );
  let mailbox = "4d544633" + "ab".repeat(28);
  const admin = crypto.randomUUID();
  const hash = hex(await digest(text("Bearer " + admin)));
  const push = process.env.PWA_TEST_AUTHENTICATOR === "1";
  const keys = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );
  const pubKey = Buffer.from(
    await crypto.subtle.exportKey("raw", keys.publicKey),
  ).toString("base64url");
  const source = await officeModules();
  function start(origins = "https://example.org", reject = false) {
    return startOfficeRuntime({
      source,
      resourcePersistencePath: dir,
      bindings: {
        ADMIN_TOKEN_HASH: hash,
        NODE_SIGNING_PKCS8: nodePkcs8,
        ACCOUNT_KEYS: [...roots, owner].join(","),
        PWA_ORIGIN: origins,
        ...(reject ? { MAIL_OVERFLOW: "reject" } : {}),
        ...(push
          ? {
              VAPID_PUBLIC_KEY: pubKey,
              VAPID_PRIVATE_KEY: "disabled-for-test",
              VAPID_SUBJECT: "https://example.org",
            }
          : {}),
      },
    });
  }
  let runtime = start();
  async function call(
    action,
    account,
    params = {},
    manage = false,
    token = admin,
    origin,
  ) {
    return runtime.dispatchFetch("https://office.test/v1/" + action, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(origin ? { Origin: origin } : {}),
        ...(manage ? { Authorization: "Bearer " + token } : {}),
      },
      body: JSON.stringify({ account, device: pub, mailbox, ...params }),
    });
  }
  async function signed(
    action,
    account,
    params,
    challengeMailbox = params.mailbox ?? mailbox,
    actor = { pub, device },
  ) {
    const challenge = await call("challenge", account, {
      certificate: params.certificate,
      device: actor.pub,
      mailbox: challengeMailbox,
    });
    assert.equal(challenge.status, 200);
    const { nonce } = await challenge.json();
    return signChallenge(action, account, params, actor, nonce);
  }
  async function signChallenge(action, account, params, actor, nonce) {
    const payload =
      action === "read"
        ? "page-v1:" + params.after
        : params.packet
          ? hex(await digest(text(params.packet)))
          : hex(await digest(bytes(params.event, params.event.length / 2)));
    const signature = hex(
      new Uint8Array(
        await crypto.subtle.sign(
          "Ed25519",
          actor.device.privateKey,
          text(
            [
              "mesh-talk-public-office-v1",
              action,
              account,
              actor.pub,
              params.mailbox ?? mailbox,
              nonce,
              payload,
            ].join("\n"),
          ),
        ),
      ),
    );
    return { ...params, nonce, signature };
  }
  async function makeEnvelope(size = 540) {
    const body = crypto.getRandomValues(new Uint8Array(size));
    const fields = new Uint8Array(108 + body.length);
    fields.set(bytes(mailbox, 32));
    fields.set(bytes(pub, 32), 32);
    fields.set(body.subarray(0, 8), 64);
    new DataView(fields.buffer).setBigUint64(100, BigInt(body.length), true);
    fields.set(body, 108);
    const domain = text("mesh-talk-event-v1"),
      id = await digest(join(domain, fields));
    const sig = new Uint8Array(
      await crypto.subtle.sign("Ed25519", device.privateKey, join(domain, id)),
    );
    return hex(join(id, fields, Uint8Array.of(64, 0, 0, 0, 0, 0, 0, 0), sig));
  }
  const event = await makeEnvelope();

  async function deposit(account, event, status) {
    const response = await call(
      "deposit",
      account,
      await signed("deposit", account, { event }),
    );
    assert.equal(response.status, status);
    return response.json();
  }

  async function checkQuota(account, size, count) {
    let firstEvent, firstReceipt, lastReceipt;
    for (let i = 0; i < count; i++) {
      // Keep each device below the normal per-minute challenge limit while
      // filling the account with real authenticated submissions.
      if (i % 50 === 0) {
        device = await crypto.subtle.generateKey("Ed25519", false, [
          "sign",
          "verify",
        ]);
        pub = hex(
          new Uint8Array(await crypto.subtle.exportKey("raw", device.publicKey)),
        );
        assert.equal(
          (await call("grant", account, { role: "bridge" }, true)).status,
          200,
        );
      }
      const event = await makeEnvelope(size);
      lastReceipt = await deposit(account, event, 201);
      if (i === 0) {
        firstEvent = event;
        firstReceipt = lastReceipt;
      }
    }
    const rejected = await makeEnvelope(size);
    assert.deepEqual(await deposit(account, rejected, 507), {});
    assert.deepEqual(await deposit(account, firstEvent, 200), firstReceipt);
    const after = lastReceipt.cursor;
    const read = await call(
      "read",
      account,
      await signed("read", account, { after }),
    );
    assert.equal(read.status, 200);
    assert.deepEqual(await read.json(), { items: [], more: false });
    if (account === roots[2]) {
      // The bridge filled the account without registering any phone route.
      const control = "4d544633" + "00".repeat(28);
      const inventory = { pub, device };
      const grant = { role: "account", device: undefined, mailbox: undefined };
      assert.equal((await call("grant", account, grant, true)).status, 200);
      const bridge = { role: "account-bridge", mailbox: undefined };
      assert.equal((await call("grant", account, bridge, true)).status, 200);
      device = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
      pub = hex(new Uint8Array(await crypto.subtle.exportKey("raw", device.publicKey)));
      const certificate = hex(new Uint8Array(await crypto.subtle.sign(
        "Ed25519", quotaKeys.privateKey,
        join(text("mesh-talk-device-cert-v1"), bytes(account, 32), bytes(pub, 32)),
      )));
      const proof = await signed("deposit", account, { certificate, event: await makeEnvelope() });
      assert.equal((await call("deposit", account, proof)).status, 507);
      const query = await signed("presence-bridge", account, {
        device: inventory.pub, mailbox: control, packet: '{"discover":true}',
      }, control, inventory);
      const result = await call("presence-bridge", account, query);
      assert.equal(result.status, 200);
      assert.deepEqual((await result.json()).mailboxes, [], "rejected deposit published a route");
    }
    return { firstReceipt, lastReceipt, firstEvent, rejected };
  }

  const certificate = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        nodeKeys.privateKey,
        join(
          text("mesh-talk-device-cert-v1"),
          bytes(owner, 32),
          bytes(pub, 32),
        ),
      ),
    ),
  );

  async function leasePacket(account, expires, signatureOverride, box = mailbox) {
    const lease = JSON.stringify({
      account,
      device: pub,
      mailbox: box,
      expires,
    });
    const signature =
      signatureOverride ??
      hex(
        new Uint8Array(
          await crypto.subtle.sign(
            "Ed25519",
            device.privateKey,
            text("mesh-talk-office-presence-v1\n" + lease),
          ),
        ),
      );
    return JSON.stringify({ lease, signature });
  }
  async function announce(account, expires, signatureOverride, certificate) {
    return signed("presence", account, {
      certificate,
      packet: await leasePacket(account, expires, signatureOverride),
    });
  }

  async function checkProviderMigration() {
    const original = runtime;
    const from = await mkdtemp(pathJoin(dir, "from-"));
    const to = await mkdtemp(pathJoin(dir, "to-"));
    const rotated = crypto.randomUUID();
    const settings = {
      ADMIN_TOKEN_HASH: hex(await digest(text("Bearer " + rotated))),
      NODE_SIGNING_PKCS8: nodePkcs8,
      ACCOUNT_KEYS: [owner, roots[1]].join(","),
      PWA_ORIGIN: "https://example.org",
    };
    await writeFile(
      pathJoin(from, "settings.json"),
      JSON.stringify({
        ...settings,
        ADMIN_TOKEN_HASH: hash,
      }),
      { mode: 0o600 },
    );
    await writeFile(pathJoin(to, "settings.json"), JSON.stringify(settings), {
      mode: 0o600,
    });
    const account = owner;
    const contacts = "4d544633" + "4b".repeat(28);
    const inventoryKey = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
    const inventoryId = hex(new Uint8Array(await crypto.subtle.exportKey("raw", inventoryKey.publicKey)));
    const checkInventory = async () => {
      const control = "4d544633" + "00".repeat(28);
      const proof = await signed("presence-bridge", account, {
        device: inventoryId, mailbox: control, packet: '{"discover":true}',
      }, control, { device: inventoryKey, pub: inventoryId });
      const result = await call("presence-bridge", account, proof);
      assert.equal(result.status, 200);
      assert.deepEqual((await result.json()).mailboxes, [contacts]);
    };
    const delegates = ["32".repeat(32), "33".repeat(32)];
    const delegated = "4d544633" + "4c".repeat(28);
    const directory = async (body, box = contacts) =>
      call("directory", account, await signed("directory", account, {
        mailbox: box, packet: JSON.stringify(body),
      }));
    const initial = { revision: 1, data: "fixture 🌐" };
    const updated = { revision: 3, data: "sealed update 🌐" };
    const checkDirectory = async (expected) => {
      assert.equal((await directory({ revision: 0 }, mailbox)).status, 403);
      assert.deepEqual(await (await directory({ revision: 0 })).json(), expected);
      assert.equal((await directory({ revision: 0, data: "bad" })).status, 400);
      assert.equal((await directory({ revision: 2, data: null })).status, 400);
      assert.equal((await directory({ revision: 2 ** 53 })).status, 400);
      assert.equal((await directory({ revision: 4, data: "x".repeat(120 * 1024 + 1) })).status, 400);
      assert.deepEqual(await (await directory({ revision: expected.revision, data: "conflict" })).json(),
        { revision: expected.revision, data: null });
      assert.deepEqual(await (await directory({ revision: 0 })).json(), expected);
    };
    const archived = pathJoin(from, "snapshot.json");
    const rollback = pathJoin(to, "snapshot.json");
    const nodeSnapshot = (action, directory, file, identity = owner) =>
      promisify(execFile)(
        process.execPath,
        [
          "office-snapshot-cli.mjs",
          action,
          pathJoin(directory, "settings.json"),
          pathJoin(directory, "host"),
          account,
          identity,
          file,
        ],
        { cwd: import.meta.dirname, timeout: 10000 },
      );
    const mobileProof = (data) => signed("mobile", account, {
      mailbox: contacts, packet: JSON.stringify(data),
    });
    const mobile = async (data, expected = 200) => {
      const reply = await call("mobile", account, await mobileProof(data));
      assert.equal(reply.status, expected, "migration " + data.op);
      if (expected === 200) return reply.json();
    };
    async function checkBoundResponse(data, expected) {
      if (!data.response) return mobile(data, expected);
      await mobile({ op: "remove", response: data.response }, 403);
      const result = await mobile(data, expected);
      await mobile(data, 403);
      return result;
    }
    async function signSnapshot(value) {
      const payload = JSON.stringify(value).replace(
        /[^\x00-\x7f]/g,
        (ch) => "\\u" + ch.charCodeAt(0).toString(16).padStart(4, "0"),
      );
      const signature = hex(new Uint8Array(await crypto.subtle.sign(
        "Ed25519", nodeKeys.privateKey,
        text("mesh-talk-public-office-snapshot-v1\n" + payload),
      )));
      return { payload, signature };
    }
    let authenticator, sourceId;
    async function checkNativeRestore(file, withAlert, deniedAlerts) {
      const { spawn } = await import("node:child_process");
      const { createServer } = await import("node:net");
      const binary = process.env.MESH_TALK_NODE;
      const key = pathJoin(from, "signing-key");
      const password = pathJoin(from, "password");
      const keystore = pathJoin(from, "native", "device");
      const grants = pathJoin(from, "rules.json");
      await writeFile(key, nodePkcs8, { mode: 0o600 });
      await writeFile(password, "test-password", { mode: 0o600 });
      await writeFile(grants, JSON.stringify([
        { role: "revocation-source", account, key: owner },
      ]));
      const restore = (input, provision, target = account, pushKey) =>
        promisify(execFile)(binary, [
          "office-snapshot", input, "--account", target, "--office-key", owner,
          "--origin", settings.PWA_ORIGIN, "--restore-keystore", keystore,
          "--password-file", password,
          ...(provision ? ["--provision-signing-key-file", key] : []),
          ...(pushKey ? ["--push-key", pushKey] : []),
        ], { timeout: 15000 });
      const badAlert = pathJoin(from, "invalid-alert.snapshot");
      const noProvider = await signSnapshot({ ...withAlert, pushKey: null });
      await writeFile(badAlert, JSON.stringify(noProvider), { mode: 0o600 });
      await assert.rejects(restore(badAlert, true), /unsupported native account state/);
      for (const invalid of deniedAlerts) {
        await writeFile(badAlert, JSON.stringify(invalid));
        const refused = /invalid or incompatible public office snapshot|unsupported native account state/;
        await assert.rejects(promisify(execFile)(binary, [
          "office-snapshot", badAlert, "--account", account, "--office-key", owner,
          "--origin", settings.PWA_ORIGIN, "--push-key", pubKey,
        ], { timeout: 15000 }), refused);
        await assert.rejects(restore(badAlert, true, account, pubKey), refused);
        await assert.rejects(stat(pathJoin(from, "native")), { code: "ENOENT" });
      }
      if (authenticator) {
        const rejectCredential = async (change) => {
          const source = JSON.parse(JSON.parse(await readFile(file, "utf8")).payload);
          change(source.state);
          const { payload, signature } = await signSnapshot(source);
          const bad = pathJoin(from, "invalid-credential.snapshot");
          await writeFile(bad, JSON.stringify({ payload, signature }), { mode: 0o600 });
          await assert.rejects(restore(bad, true), /invalid or incompatible public office snapshot/);
        };
        await rejectCredential(({ passkey }) => passkey.push(passkey[0]));
        await rejectCredential(({ revoked }) => revoked.push([pub]));
        for (const patch of [
          { publicKey: [0] },
          { userVerified: false },
          { backupEligible: false, backupState: true },
          { counter: -1 },
        ]) {
          await rejectCredential(({ passkey }) => {
            passkey[0][1] = JSON.stringify({ ...JSON.parse(passkey[0][1]), ...patch });
          });
        }
      }
      const { stdout } = await restore(file, true);
      assert.equal(JSON.parse(stdout).restored, true);
      await assert.rejects(restore(file, true));
      await assert.rejects(restore(file, false));
      const disabledAccount = roots[1];
      const disabledFile = pathJoin(from, "disabled.snapshot");
      const disabled = JSON.parse(JSON.parse(await readFile(file, "utf8")).payload);
      disabled.account = disabledAccount;
      for (const table of Object.keys(disabled.state)) {
        if (table !== "mail") disabled.state[table] = [];
      }
      disabled.state.settings = [[1]];
      const importDisabled = async () => {
        const { payload, signature } = await signSnapshot(disabled);
        await writeFile(disabledFile, JSON.stringify({ payload, signature }), { mode: 0o600 });
        return restore(disabledFile, false, disabledAccount);
      };
      disabled.state.account_access = [[1]];
      await assert.rejects(importDisabled());
      disabled.state.account_access = [];
      assert.equal(JSON.parse((await importDisabled()).stdout).restored, true);
      await assert.rejects(importDisabled());
      const pushFile = pathJoin(from, "vapid.json");
      if (push) await writeFile(pushFile, JSON.stringify({
        VAPID_SUBJECT: "mailto:operator@example.org",
        VAPID_PUBLIC_KEY: pubKey,
        VAPID_PRIVATE_KEY: (await crypto.subtle.exportKey("jwk", keys.privateKey)).d,
      }), { mode: 0o600 });
      async function withNative(check, notifications = false) {
        const port = createServer().listen(0, "127.0.0.1");
        await once(port, "listening");
        const http = port.address().port;
        await new Promise((done) => port.close(done));
        const child = spawn(binary, [
          "--name", "Imported", "--keystore", keystore, "--password-file", password,
          "--post-office", "--port", "0", "--discovery-port", "0",
          "--office-http-public", "--office-http-port", String(http),
          "--office-http-grants", grants, "--pwa-origin", settings.PWA_ORIGIN,
          ...(notifications ? ["--office-push-file", pushFile] : []),
        ], { stdio: ["ignore", "ignore", "inherit"] });
        const exited = once(child, "exit");
        const previous = runtime;
        try {
          runtime = {
            dispatchFetch(url, init) {
              return fetch("http://127.0.0.1:" + http + new URL(url).pathname, {
                ...init, signal: AbortSignal.timeout(5000),
              });
            },
          };
          let identity;
          for (let i = 0; i < 100 && child.exitCode === null; i++) {
            try {
              identity = await call("identity", account, { client: "11".repeat(32) });
              break;
            } catch {
              await new Promise((done) => setTimeout(done, 100));
            }
          }
          assert.equal((await identity?.json())?.publicKey, owner);
          assert.equal((await call("challenge", account, { device: revoked })).status, 403);
          assert.equal((await call("challenge", disabledAccount, { mailbox: contacts })).status, 403);
          await checkInventory();
          await check();
        } finally {
          runtime = previous;
          if (child.exitCode === null) child.kill();
          await exited;
        }
      }
      const deny = async (device) => {
        const signature = hex(new Uint8Array(await crypto.subtle.sign(
          "Ed25519", nodeKeys.privateKey,
          text(["mesh-talk-office-deny-v1", account, device].join("\n")),
        )));
        assert.equal((await call("deny", account, { device, signature })).status, 200);
      };
      const delegatedAccess = () =>
        call("challenge", account, { mailbox: delegated, certificate });
      const output = pathJoin(from, "native-return.json");
      const exportNative = (destination, target = account, origin = settings.PWA_ORIGIN, pushKey, source = keystore) =>
        promisify(execFile)(binary, [
          "office-snapshot", destination, "--account", target, "--office-key", owner,
          "--origin", origin, "--export-keystore", source, "--password-file", password,
          ...(pushKey ? ["--push-key", pushKey] : []),
          "--grants", grants,
        ], { timeout: 15000 });
      let credential, beforeRestart, newest, nativeId;
      await withNative(async () => {
        await checkDirectory(initial);
        await assert.rejects(exportNative(output));
        await assert.rejects(stat(output), { code: "ENOENT" });
        if (push) {
          assert.equal((await mobile({ op: "status" })).id, sourceId);
          assert.equal(await authenticator.submit(mobile, "remove", 403), sourceId);
          assert.equal((await mobile({ op: "status" })).id, sourceId);
          assert.equal(await authenticator.submit(mobile, "remove"), sourceId);
          assert.equal((await mobile({ op: "status" })).id, null);
          console.log("Original authenticator verified across Node, Worker and native. Repeated counter rejected");
          nativeId = await authenticator.submit(mobile, "register");
        }
        await deny(delegates[0]);
        assert.equal((await delegatedAccess()).status, 200);
        const request = await signed("directory", account, {
          mailbox: delegated, certificate, packet: JSON.stringify(initial),
        });
        await deny(delegates[1]);
        assert.equal((await call("directory", account, request)).status, 403);
        assert.equal((await delegatedAccess()).status, 403);
        assert.equal((await directory(updated)).status, 200);
        assert.deepEqual(await (await directory(initial)).json(), updated);
        assert.equal((await call("read", account, pending)).status, 403);
        const read = await call("read", account, await signed("read", account, { after: 0 }));
        const { items } = await read.json();
        assert.deepEqual(items.map((item) => item.event), [event]);
        assert.deepEqual(await deposit(account, event, 200), receipt);
        newest = await makeEnvelope();
        assert.equal((await deposit(account, newest, 200)).cursor, retired.cursor + 1);
        console.log("Native restore preserved the source receipt, deleted tail and denial");
      });
      const rules = await readFile(grants, "utf8");
      await writeFile(grants, JSON.stringify([
        ...JSON.parse(rules), { role: "revoked", account, device: pub, mailbox: contacts },
      ]));
      await assert.rejects(exportNative(output), /unrepresentable or unknown account policy/);
      await writeFile(grants, rules);
      await assert.rejects(exportNative(output, account, "https://foreign.example.org"));
      await assert.rejects(exportNative(output, roots[3]));
      const summary = JSON.parse((await exportNative(output)).stdout);
      assert.equal(summary.cursor, retired.cursor + 1);
      assert.equal(summary.retainedEnvelopes, 2);
      if (process.platform !== "win32") assert.equal((await stat(output)).mode & 0o777, 0o600);
      const handoff = await readFile(output, "utf8");
      await assert.rejects(exportNative(output));
      assert.equal(await readFile(output, "utf8"), handoff);
      const disabledOutput = pathJoin(from, "disabled-return.json");
      await exportNative(disabledOutput, disabledAccount);
      const disabledState = JSON.parse(JSON.parse(await readFile(disabledOutput, "utf8")).payload).state;
      assert.deepEqual(disabledState.settings, [[1]]);
      assert.deepEqual(disabledState.grants, []);
      const folder = "rollback-from-native";
      await startProvider(true, folder);
      assert.equal((await rpc("import", JSON.parse(handoff))).status, 200);
      await startProvider(false, folder);
      await checkInventory();
      await checkDirectory(updated);
      assert.equal((await delegatedAccess()).status, 403);
      for (const device of [revoked, ...delegates])
        assert.equal((await call("challenge", account, { device })).status, 403);
      assert.deepEqual(await deposit(account, event, 200), receipt);
      const restored = await call("read", account, await signed("read", account, { after: 0 }));
      assert.deepEqual((await restored.json()).items.map((item) => item.event), [event, newest]);
      if (push) {
        assert.equal((await mobile({ op: "status" })).id, nativeId);
        assert.equal(await authenticator.submit(mobile, "remove"), nativeId);
      }
      await startProvider(true, folder);
      console.log("Native rollback preserved latest custody, device denials, directory and credentials");
      if (push) {
        const params = {
          token: "ab".repeat(16),
          subscription: {
            endpoint: "https://web.push.apple.com/fake",
            keys: { auth: Buffer.alloc(16).toString("base64url"), p256dh: pubKey },
          },
        };
        await withNative(async () => {
          assert.equal((await mobile({ op: "status" })).pushKey, pubKey);
          await mobile({ op: "subscribe", ...params, subscription: {
            ...params.subscription, endpoint: "https://127.0.0.1/fake",
          } }, 400);
          const swapped = (data, expected) => mobile(
            data.response ? { ...data, token: "cd".repeat(16) } : data, expected,
          );
          await authenticator.submit(swapped, "subscribe", 403, params);
          assert.equal((await mobile({ op: "status" })).enabled, false);
          await authenticator.submit(checkBoundResponse, "subscribe", 200, params);
          assert.equal((await mobile({ op: "status" })).enabled, true);
        }, true);
        const alertFile = pathJoin(from, "native-alert.json");
        await assert.rejects(exportNative(alertFile));
        await exportNative(alertFile, account, settings.PWA_ORIGIN, pubKey);
        const snapshot = JSON.parse(await readFile(alertFile, "utf8"));
        const alertState = JSON.parse(snapshot.payload);
        assert.equal(alertState.pushKey, pubKey);
        assert.equal(alertState.state.alerts.length, 1);
        const [alert] = alertState.state.alerts;
        assert.deepEqual(JSON.parse(alert[2]), { ...params.subscription, origin: settings.PWA_ORIGIN });
        assert.equal(alert[3], params.token);
        // Keep the simulated queue offline. No provider receives a network request.
        alert[4] = Date.now() + 60000;
        alert[5] = 2;
        const folder = "push-return";
        await startProvider(true, folder, true);
        assert.equal((await rpc("import", await signSnapshot(alertState))).status, 200);
        const returned = await (await rpc("export")).json();
        const inbound = pathJoin(from, "worker-alert.json");
        const fresh = pathJoin(from, "alert-profile", "device");
        const transfer = (pushKey) => promisify(execFile)(binary, [
          "office-snapshot", inbound, "--account", account, "--office-key", owner,
          "--origin", settings.PWA_ORIGIN, "--restore-keystore", fresh,
          "--password-file", password, "--provision-signing-key-file", key,
          "--push-key", pushKey,
        ], { timeout: 15000 });
        await writeFile(inbound, JSON.stringify(returned), { mode: 0o600 });
        await assert.rejects(transfer("wrong-key"));
        const invalid = JSON.parse(returned.payload);
        invalid.state.alerts[0][2] = JSON.stringify({
          ...params.subscription, origin: settings.PWA_ORIGIN, endpoint: "https://localhost/fake",
        });
        await writeFile(inbound, JSON.stringify(await signSnapshot(invalid)));
        await assert.rejects(transfer(pubKey));
        await writeFile(inbound, JSON.stringify(returned));
        await transfer(pubKey);
        const check = pathJoin(from, "roundtrip-alert.json");
        await exportNative(check, account, settings.PWA_ORIGIN, pubKey, fresh);
        const final = JSON.parse(JSON.parse(await readFile(check, "utf8")).payload);
        assert.deepEqual(final.state.alerts, alertState.state.alerts);
        await withNative(async () => {
          assert.equal((await mobile({ op: "status" })).enabled, true);
          await mobile({ op: "unsubscribe" });
          assert.equal((await mobile({ op: "status" })).enabled, false);
        }, true);
        console.log("Native VAPID subscription, bound assertion, restart and mute passed");
      }
      if (push) await withNative(async () => {
        const { checkMobile } = await import("../../scripts/validation/pwa-mobile.mjs");
        assert.equal(await authenticator.submit(mobile, "remove"), nativeId);
        beforeRestart = await checkMobile(mobile, { push: false });
        credential = (await mobile({ op: "status" })).id;
        assert.ok(credential);
      });
      await withNative(async () => {
        await checkDirectory(updated);
        if (push) {
          await mobile(beforeRestart, 403);
          assert.equal((await mobile({ op: "status" })).id, credential);
        }
        const staleMobile = await mobileProof({ op: "status" });
        const stale = await signed("directory", account, {
          mailbox: contacts, packet: JSON.stringify({ revision: 0 }),
        });
        assert.equal((await delegatedAccess()).status, 403);
        await deny(pub);
        assert.equal((await call("mobile", account, staleMobile)).status, 403);
        assert.equal((await call("directory", account, stale)).status, 403);
      });
      await withNative(async () => {
        assert.equal((await call("challenge", account, { mailbox: contacts })).status, 403);
      });
      const withdrawn = pathJoin(from, "after-denial.json");
      await exportNative(withdrawn);
      const deniedSnapshot = JSON.parse(await readFile(withdrawn, "utf8"));
      const state = JSON.parse(deniedSnapshot.payload).state;
      assert.ok(state.revoked.some(([id]) => id === pub));
      for (const table of ["passkey", "directory", "grants", "bridges", "paired_access"])
        assert.ok(state[table].every(([id]) => id !== pub));
      await startProvider(true, "after-native-denial");
      assert.equal((await rpc("import", deniedSnapshot)).status, 200);
      await startProvider(false, "after-native-denial");
      assert.equal((await call("challenge", account, { mailbox: contacts })).status, 403);
    }
    let provider;
    async function startProvider(maintenance, folder = "migration-worker", alerts = false, origins = settings.PWA_ORIGIN) {
      await provider?.dispose();
      provider = startOfficeRuntime({
        source,
        resourcePersistencePath: pathJoin(dir, folder),
        bindings: {
          ...settings,
          PWA_ORIGIN: origins,
          ...(alerts ? {
            VAPID_PUBLIC_KEY: pubKey, VAPID_PRIVATE_KEY: "disabled-for-test",
            VAPID_SUBJECT: "https://example.org",
          } : {}),
          OFFICE_MIGRATION_ACCOUNT: maintenance ? account : "",
        },
        operator: {
          name: "test-operator",
          routes: ["operator.test/*"],
          compatibilityDate: "2026-07-01",
          modules: true,
          durableObjects: {
            MAIL: { className: "AccountMail", scriptName: "office" },
          },
          script: `export default {
          async fetch(request, env) {
            const { name, account, identity, snapshot, operation } = await request.json();
            const stub = env.MAIL.getByName(name);
            try {
              if (operation === "export") return Response.json(await stub.exportSnapshot(account, identity));
              if (operation === "import") await stub.importSnapshot(account, identity, snapshot);
              if (operation === "rearm") await stub.rearmMigratedAccount(account);
              return Response.json({});
            } catch { return Response.json({}, { status: 409 }); }
          },
        }`,
        },
      });
      runtime = provider;
    }
    const rpc = (operation, snapshot, name = account, identity = owner) =>
      provider.dispatchFetch("https://operator.test/", {
        method: "POST",
        body: JSON.stringify({ operation, account, identity, snapshot, name }),
      });
    const revoked = "3a".repeat(32);
    let receipt, retired, pending, page;
    try {
      await withNodeOffice(from, async (node) => {
        runtime = node;
        assert.equal(
          (await call("grant", account, { role: "bridge" }, true)).status,
          200,
        );
        assert.equal(
          (
            await call(
              "grant",
              account,
              { role: "bridge", device: revoked },
              true,
            )
          ).status,
          200,
        );
        assert.equal(
          (await call("revoke", account, { device: revoked }, true)).status,
          200,
        );
        assert.equal((await call("grant", account,
          { role: "device", certificate, mailbox: contacts }, true)).status, 200);
        for (const device of delegates) {
          assert.equal((await call("grant", account, {
            role: "bridge", device, mailbox: delegated, acceptPaired: true,
          }, true)).status, 200);
        }
        assert.equal((await directory(initial)).status, 200);
        await checkDirectory(initial);
        const accountGrant = { role: "account", device: undefined, mailbox: undefined };
        assert.equal((await call("grant", account, accountGrant, true)).status, 200);
        assert.equal((await call("grant", account, {
          role: "account-bridge", device: inventoryId, mailbox: undefined,
        }, true)).status, 200);
        const savedMailbox = mailbox;
        mailbox = contacts;
        const lease = await announce(account, Math.floor(Date.now() / 1000) + 14, undefined, certificate);
        assert.equal((await call("presence", account, lease)).status, 200);
        mailbox = savedMailbox;
        assert.equal((await call("revoke", account, accountGrant, true)).status, 200);
        await checkInventory();
        receipt = await deposit(account, event, 201);
        retired = await deposit(account, await makeEnvelope(), 201);
        if (push && process.env.PWA_TEST_NATIVE_SNAPSHOT === "1") {
          const { startOfficeAuthenticator } = await import("../../scripts/validation/pwa-mobile.mjs");
          authenticator = await startOfficeAuthenticator();
          sourceId = await authenticator.submit(mobile, "register");
          assert.equal((await mobile({ op: "status" })).id, sourceId);
        }
        pending = await signed("read", account, { after: 0 });
        await assert.rejects(
          nodeSnapshot("export", from, archived),
          /post-office directory writer lock/,
        );
      });
      // Model an expired tail already reclaimed by the stopped source.
      const { DatabaseSync } = await import("node:sqlite");
      const nativeArchive = pathJoin(from, "native-snapshot.json");
      const hostFile = pathJoin(from, "host", account + ".sqlite");
      const stopped = new DatabaseSync(hostFile);
      try {
        assert.equal(
          stopped.prepare("DELETE FROM mail WHERE cursor=?").run(retired.cursor).changes,
          1,
        );
      } finally {
        stopped.close();
      }
      if (process.env.PWA_TEST_NATIVE_SNAPSHOT === "1")
        await nodeSnapshot("export", from, nativeArchive);
      const db = new DatabaseSync(hostFile);
      try {
        const point = Uint8Array.from(Buffer.from(pubKey, "base64url"));
        const publicKey = isoCBOR.encode(new Map([
          [1, 2], [3, -7], [-1, 1], [-2, point.slice(1, 33)], [-3, point.slice(33)],
        ]));
        db.prepare("INSERT OR IGNORE INTO passkey(device,credential) VALUES(?,?)").run(
          pub,
          JSON.stringify({
            origin: settings.PWA_ORIGIN, id: "AQID", counter: 3, publicKey: Array.from(publicKey),
            userVerified: true, backupEligible: false, backupState: false,
          }),
        );
      } finally {
        db.close();
      }
      await nodeSnapshot("export", from, archived);
      if (process.platform !== "win32")
        assert.equal((await stat(archived)).mode & 0o777, 0o600);
      await assert.rejects(
        nodeSnapshot("export", from, archived),
        /Office snapshot operation failed/,
      );
      const snapshot = JSON.parse(await readFile(archived, "utf8"));
      const exported = JSON.parse(snapshot.payload);
      assert.equal(exported.cursor, retired.cursor);
      assert.equal(exported.state.mail.length, 1);
      assert.deepEqual(exported.state.revoked, [[revoked]]);
      assert.equal(exported.state.directory[0][3], "fixture 🌐");
      assert.equal(exported.state.passkey[0][0], pub);
      assert.deepEqual(exported.state.alerts, []);
      // Exercise a real phone grant, separate from the bridge on mailbox.
      const withAlert = structuredClone(exported);
      withAlert.pushKey = pubKey;
      const subscription = JSON.stringify({
        origin: settings.PWA_ORIGIN,
        endpoint: "https://web.push.apple.com/fixture",
        keys: { auth: Buffer.alloc(16).toString("base64url"), p256dh: pubKey },
      });
      withAlert.state.alerts.push([
        pub, contacts, subscription, "ab".repeat(16), Date.now() + 86400000, 1, "fixture-revision",
      ]);
      // A signed multi-site export must preserve the second site's ownership.
      const dual = structuredClone(withAlert);
      dual.origin = "https://preview.example.org," + settings.PWA_ORIGIN;
      await startProvider(true, "multi-site", true, dual.origin);
      for (const [table, column] of [["passkey", 1], ["alerts", 2]]) {
        const row = dual.state[table][0];
        const value = JSON.parse(row[column]);
        assert.equal(value.origin, settings.PWA_ORIGIN);
        delete value.origin;
        row[column] = JSON.stringify(value);
        assert.equal((await rpc("import", await signSnapshot(dual))).status, 409);
        row[column] = JSON.stringify({ ...value, origin: "https://unknown.example.org" });
        assert.equal((await rpc("import", await signSnapshot(dual))).status, 409);
        row[column] = JSON.stringify({ ...value, origin: settings.PWA_ORIGIN });
      }
      assert.equal((await rpc("import", await signSnapshot(dual))).status, 200);
      const transferred = await (await rpc("export")).json();
      assert.deepEqual(JSON.parse(transferred.payload), dual);
      if (process.env.PWA_TEST_NATIVE_SNAPSHOT === "1") {
        const input = pathJoin(from, "multi-site.snapshot");
        await writeFile(input, JSON.stringify(transferred), { mode: 0o600 });
        const verify = (origins) => promisify(execFile)(process.env.MESH_TALK_NODE, [
          "office-snapshot", input, "--account", account, "--office-key", owner,
          "--origin", origins, "--push-key", pubKey,
        ], { timeout: 10000 });
        await assert.rejects(verify(dual.origin.split(",").reverse().join(",")));
        assert.equal(JSON.parse((await verify(dual.origin)).stdout).cursor, dual.cursor);
      }
      await startProvider(true, "alert-policy", true);
      const deniedAlerts = [];
      const omitOrigin = (row, column) => {
        const value = JSON.parse(row[column]);
        delete value.origin;
        row[column] = JSON.stringify(value);
      };
      for (const change of [
        (s) => omitOrigin(s.passkey[0], 1),
        (s) => omitOrigin(s.alerts[0], 2),
        (s) => { s.alerts[0][1] = mailbox; },
        (s) => { s.alerts[0][0] = revoked; },
        (s) => { s.alerts[0][2] = "{}"; },
        (s) => { s.alerts[0][4] = 0; },
        (s) => { s.alerts[0][5] = 5; },
        (s) => { s.alerts[0][6] = ""; },
        (s) => { s.grants = s.bridges; },
        (s) => { s.account_access = [[1]]; s.alerts[0][0] = inventoryId; },
        (s) => {
          s.account_access = [[1]];
          s.alerts = Array.from({ length: 257 }, (_, i) =>
            [i.toString(16).padStart(64, "0"), ...s.alerts[0].slice(1)]);
        },
      ]) {
        const invalid = structuredClone(withAlert);
        change(invalid.state);
        const signedInvalid = await signSnapshot(invalid);
        deniedAlerts.push(signedInvalid);
        assert.equal((await rpc("import", signedInvalid)).status, 409);
      }
      const signedAlert = await signSnapshot(withAlert);
      assert.equal((await rpc("import", signedAlert)).status, 200);
      assert.deepEqual(JSON.parse((await (await rpc("export")).json()).payload).state.alerts,
        withAlert.state.alerts);

      if (process.env.PWA_TEST_NATIVE_SNAPSHOT === "1") {
        assert.ok(process.env.MESH_TALK_NODE, "Native snapshot check needs MESH_TALK_NODE");
        const { stdout } = await promisify(execFile)(
          process.env.MESH_TALK_NODE,
          [
            "office-snapshot", archived, "--account", account, "--office-key", owner,
            "--origin", settings.PWA_ORIGIN,
          ],
          { timeout: 10000 },
        );
        assert.deepEqual(JSON.parse(stdout), {
          cursor: retired.cursor,
          retainedEnvelopes: 1,
          ciphertextBytes: event.length / 2,
        });
        let sourceFile = nativeArchive;
        if (authenticator) {
          const folder = "migration-credential-worker";
          await startProvider(true, folder);
          const input = JSON.parse(await readFile(nativeArchive, "utf8"));
          assert.equal((await rpc("import", input)).status, 200);
          // Enable the provider so the test reaches the passkey challenge.
          await startProvider(false, folder, true);
          await authenticator.saveCounter();
          // The Worker verifies and advances the counter before reporting
          // that this mailbox has no alert subscription.
          assert.equal(await authenticator.submit(checkBoundResponse, "test", 404), sourceId);
          await startProvider(true, folder);
          const result = await rpc("export");
          assert.equal(result.status, 200);
          const output = await result.json();
          const counter = (snapshot) =>
            JSON.parse(JSON.parse(snapshot.payload).state.passkey[0][1]).counter;
          assert.ok(counter(output) > counter(input));
          sourceFile = pathJoin(from, "worker-credential.snapshot");
          await writeFile(sourceFile, JSON.stringify(output), { mode: 0o600 });
        }
        await checkNativeRestore(sourceFile, withAlert, deniedAlerts);
      }

      await startProvider(true);
      assert.equal((await call("challenge", account)).status, 503);
      assert.equal((await rpc("import", snapshot, roots[1])).status, 409);
      assert.equal(
        (await rpc("import", snapshot, account, "0f".repeat(32))).status,
        409,
      );
      assert.equal(
        (await rpc("import", { ...snapshot, payload: snapshot.payload + " " }))
          .status,
        409,
      );
      // Sign valid ASCII payloads so rejection exercises row validation.
      async function rejectRows(change) {
        const invalid = JSON.parse(snapshot.payload);
        change(invalid.state);
        const { payload, signature } = await signSnapshot(invalid);
        assert.equal((await rpc("import", { payload, signature })).status, 409);
      }
      await rejectRows((state) => { state.alerts = withAlert.state.alerts; });
      await rejectRows(({ passkey }) => { passkey[0][1] = "{}"; });
      await rejectRows(({ passkey }) => passkey.push(["34".repeat(32), passkey[0][1]]));
      await rejectRows(({ revoked }) => revoked.push([pub]));
      await rejectRows(({ routes }) => { routes[0][1] = 0; });
      await rejectRows(({ routes }) => { routes[0][0] = "4d544633" + "00".repeat(28); });
      await rejectRows(({ account_bridges }) => { account_bridges[0][0] = "invalid"; });
      await rejectRows(({ revoked }) => revoked.push(...revoked));
      await rejectRows(({ directory }) => { directory[0][2] = 0; });
      await rejectRows(({ directory }) => { directory[0][3] = "x".repeat(120 * 1024 + 1); });
      await rejectRows(({ directory }) => {
        for (let i = 1; i <= 64; i++)
          directory.push([i.toString(16).padStart(64, "0"), contacts, 1, "sealed"]);
      });
      const [winner, loser] = await Promise.all([
        rpc("import", snapshot),
        rpc("import", snapshot),
      ]);
      assert.deepEqual([winner.status, loser.status].sort(), [200, 409]);
      assert.deepEqual(await (await rpc("export")).json(), snapshot);

      await startProvider(false);
      assert.equal((await rpc("export")).status, 409);
      assert.equal((await rpc("rearm")).status, 200);
      await checkDirectory(initial);
      await checkInventory();
      assert.equal((await call("read", account, pending)).status, 403);
      assert.equal(
        (await call("challenge", account, { device: revoked })).status,
        403,
      );
      assert.deepEqual(await deposit(account, event, 200), receipt);
      const next = await deposit(account, await makeEnvelope(), 201);
      assert.equal(next.cursor, retired.cursor + 1);
      page = await (
        await call(
          "read",
          account,
          await signed("read", account, { after: 0 }),
        )
      ).json();
      assert.equal(page.items.length, 2);
      assert.equal((await call("revoke", account, {}, true)).status, 403);

      // Rollback is another handoff from the now-current writer, including
      // revocations applied since the first export.
      assert.equal(
        (await call("revoke", account, {}, true, rotated)).status,
        200,
      );
      await startProvider(true);
      const current = await rpc("export");
      assert.equal(current.status, 200);
      const currentSnapshot = await current.text();
      await writeFile(rollback, currentSnapshot, { mode: 0o600 });
      await assert.rejects(
        nodeSnapshot("import", to, rollback, "0f".repeat(32)),
        /identity mismatch/,
      );
      await nodeSnapshot("import", to, rollback);
      await assert.rejects(
        nodeSnapshot("import", to, archived),
        /already contains account state/,
      );
      await withNodeOffice(to, async (node) => {
        runtime = node;
        assert.equal((await call("challenge", account)).status, 403);
        assert.equal(
          (await call("challenge", account, { device: revoked })).status,
          403,
        );
        assert.equal(
          (await call("grant", account, { role: "bridge" }, true, rotated))
            .status,
          200,
        );
        const read = await signed("read", account, { after: 0 });
        assert.deepEqual(
          await (await call("read", account, read)).json(),
          page,
        );
        assert.deepEqual(await deposit(account, event, 200), receipt);
        assert.equal(
          (await deposit(account, await makeEnvelope(), 201)).cursor,
          next.cursor + 1,
        );
      });
    } finally {
      await provider?.dispose();
      await authenticator?.close();
      runtime = original;
    }
  }

  try {
    await checkProviderMigration();
    for (const origin of ["https://example.org", "https://untrusted.invalid"]) {
      const denied = await runtime.dispatchFetch(
        "https://office.test/v1/challenge",
        {
          method: "POST",
          headers: { Origin: origin, "Content-Type": "application/json" },
          body: JSON.stringify({
            account: "ff".repeat(32),
            device: pub,
            mailbox,
          }),
        },
      );
      assert.equal(denied.status, 403);
      assert.equal(
        denied.headers.get("Access-Control-Allow-Origin"),
        origin === "https://example.org" ? origin : null,
      );
      assert.equal(denied.headers.get("Cache-Control"), "no-store");
    }
    assert.equal((await call("grant", roots[0])).status, 403);
    for (const account of roots.slice(0, 2))
      assert.equal(
        (await call("grant", account, { role: "bridge" }, true)).status,
        200,
      );
    // Fill a single scope without spending any of its proofs. Another
    // account remains independent and an authenticated read frees one slot.
    const limited = roots[4];
    assert.equal(
      (await call("grant", limited, { role: "bridge" }, true)).status,
      200,
    );
    const retained = await signed("read", limited, { after: 0 });
    for (let i = 1; i < 16; i++)
      assert.equal((await call("challenge", limited)).status, 200);
    const busy = await call("challenge", limited);
    assert.equal(busy.status, 429);
    assert.equal(busy.headers.get("Retry-After"), "5");
    assert.match(busy.headers.get("Access-Control-Expose-Headers"), /Retry-After/i);
    assert.equal((await call("challenge", roots[1])).status, 200);
    assert.equal((await call("read", limited, retained)).status, 200);
    assert.equal((await call("challenge", limited)).status, 200);
    assert.equal((await call("challenge", limited)).status, 429);
    async function rejectInvalidCertificates() {
      for (const invalid of [
        { certificate: "00".repeat(64) },
        { certificate: certificate.slice(2) },
        { certificate, device: "53".repeat(32) },
      ]) {
        const denied = await call(
          "grant",
          owner,
          { role: "device", ...invalid },
          true,
        );
        assert.equal(denied.status, 403);
      }
    }
    await rejectInvalidCertificates();
    const accountRule = {
      role: "account",
      device: undefined,
      mailbox: undefined,
    };
    assert.equal((await call("grant", owner, accountRule)).status, 403);
    assert.equal(
      (await call("grant", owner, { role: "account" }, true)).status,
      400,
    );
    assert.equal((await call("grant", owner, accountRule, true)).status, 200);
    // Fill only the route table. Mail capacity and rate limits are independent.
    const storage = openOfficeStorage(":memory:");
    try {
      const Account = accountClass(class {
        constructor(ctx) { this.ctx = ctx; }
      }, checks);
      const office = new Account({ storage, getWebSockets: () => [] }, {});
      await office.handle("grant", accountRule);
      for (let i = 0; i < checks.accountRouteLimit; i++) {
        storage.sql.exec(
          "INSERT INTO routes VALUES(?,?)",
          "4d544633" + (i + 1).toString(16).padStart(56, "0"),
          Date.now() + checks.retentionMs,
        );
      }
      const scope = { account: owner, device: pub, mailbox, certificate };
      const submit = async () => {
        const [status, challenge] = await office.handle("challenge", scope);
        assert.equal(status, 200);
        const proof = await signChallenge("deposit", owner, { event }, { pub, device }, challenge.nonce);
        return office.handle("deposit", { ...scope, ...proof });
      };
      assert.deepEqual(await submit(), [507, {}]);
      assert.equal(storage.sql.exec("SELECT COUNT(*) AS n FROM mail").one().n, 0);
      storage.sql.exec("UPDATE routes SET expires=1 WHERE mailbox=(SELECT MIN(mailbox) FROM routes)");
      assert.equal((await submit())[0], 201);
      assert.equal((await submit())[0], 200);
    } finally {
      storage.close();
    }
    const damaged =
      event.slice(0, -2) + (event.endsWith("00") ? "01" : "00");
    const invalid = await signed("deposit", owner, { event: damaged, certificate });
    assert.equal((await call("deposit", owner, invalid)).status, 400);
    const secondBox = "4d544633" + "17".repeat(28);
    // Both mailboxes admit this certified device. A challenge still belongs
    // only to the mailbox for which it was issued.
    const scopeRead = { certificate, mailbox: secondBox, after: 0 };
    const mismatch = await signed("read", owner, scopeRead, mailbox);
    assert.equal((await call("read", owner, mismatch)).status, 403);
    const scoped = await signed("read", owner, scopeRead);
    assert.equal((await call("read", owner, scoped)).status, 200);
    assert.equal((await call("read", owner, scoped)).status, 403);
    // Neither endpoint has an explicit mailbox grant for this bridge.
    const transport = await crypto.subtle.generateKey("Ed25519", true, [
      "sign",
      "verify",
    ]);
    const raw = async (format, key) =>
      hex(new Uint8Array(await crypto.subtle.exportKey(format, key)));
    const transportKey = await raw("raw", transport.publicKey);
    const policy = {
      role: "account-bridge",
      device: transportKey,
      mailbox: undefined,
    };
    assert.equal((await call("grant", owner, policy, true)).status, 200);
    const { mailRequest, mailProof, attachOfficeSession } =
      await import("../../packages/web-protocol/office-request.js");
    const remote = { url: "https://office.test", key: owner },
      control = "4d544633" + "00".repeat(28);
    const query = (office = remote) =>
      mailRequest(
        office,
        { signing: transport },
        owner,
        control,
        "presence-bridge",
        '{"discover":true}',
      );
    const originalFetch = globalThis.fetch;
    let localUrl;
    const calls = [];
    globalThis.fetch = async (url, init) => {
      const u = new URL(url);
      calls.push(u.hostname + u.pathname);
      if (u.hostname === "office.test")
        return runtime.dispatchFetch(u.href, init);
      if (u.hostname === "native.test" && localUrl)
        return originalFetch(localUrl + u.pathname, init);
      return originalFetch(url, init);
    };
    try {
      assert.deepEqual((await query()).mailboxes, []);
      const proof = await mailProof(
        remote,
        { signing: transport },
        owner,
        control,
        "presence-bridge",
        '{"subscribe":true}',
      );
      proof.directional = true;
      const subscription = await runtime.dispatchFetch(
        "https://office.test/v1/wake",
        {
          headers: {
            Upgrade: "websocket",
            "Sec-WebSocket-Protocol":
              "mt-mail-v2, " +
              Buffer.from(JSON.stringify(proof)).toString("base64url"),
          },
        },
      );
      assert.equal(subscription.status, 101);
      const wake = subscription.webSocket;
      const message = () =>
        once(wake, "message", { signal: AbortSignal.timeout(5000) });
      const greeting = message();
      wake.accept();
      assert.equal((await greeting)[0].data, "heartbeat-v1");
      // A certified sibling receives an opaque hint for an unopened mailbox.
      const sibling = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
      const siblingKey = await raw("raw", sibling.publicKey);
      const signature = new Uint8Array(await crypto.subtle.sign(
        "Ed25519", nodeKeys.privateKey,
        join(text("mesh-talk-device-cert-v1"), bytes(owner,32), bytes(siblingKey,32)),
      ));
      const inboxProof = await mailProof(
        { ...remote, inbox: true }, { signing: sibling, certificate: { signature } },
        owner, mailbox, "events", '{"subscribe":true}',
      );
      assert.equal(inboxProof.packet, '{"subscribe":true,"inbox":1}');
      const inboxUpgrade = await runtime.dispatchFetch("https://office.test/v1/events", {
        headers: { Origin: "https://example.org", Upgrade: "websocket",
          "Sec-WebSocket-Protocol": "mt-mail-v2, " + Buffer.from(JSON.stringify(inboxProof)).toString("base64url") },
      });
      assert.equal(inboxUpgrade.status, 101);
      const inboxSocket = inboxUpgrade.webSocket;
      const nextHint = () => once(inboxSocket, "message", {signal: AbortSignal.timeout(5000)});
      const inboxGreeting = nextHint();
      inboxSocket.accept();
      assert.equal((await inboxGreeting)[0].data, "heartbeat-v1");
      // The same certified device may opt in independently on a new socket.
      // The existing connection above must continue to receive hints only.
      const signingSibling = { signing: sibling, certificate: { signature } };
      const pushProof = await mailProof(
        { ...remote, inbox: true, pushMail: true }, signingSibling,
        owner, mailbox, "events", '{"subscribe":true}',
      );
      assert.equal(pushProof.packet, '{"subscribe":true,"inbox":1,"push":1}');
      const pushUpgrade = await runtime.dispatchFetch("https://office.test/v1/events", {
        headers: { Origin: "https://example.org", Upgrade: "websocket",
          "Sec-WebSocket-Protocol": "mt-mail-v2, " + Buffer.from(JSON.stringify(pushProof)).toString("base64url") },
      });
      assert.equal(pushUpgrade.status, 101);
      const pushSocket = pushUpgrade.webSocket;
      const nextPush = () => once(pushSocket, "message", {signal: AbortSignal.timeout(5000)});
      const pushGreeting = nextPush();
      pushSocket.accept();
      assert.equal((await pushGreeting)[0].data, "heartbeat-v1");
      const pushed = nextPush();
      const discovered = message();
      const old = mailbox;
      mailbox = secondBox;
      const phoneLease = async () => {
        const packet = await announce(
          owner,
          Math.floor(Date.now() / 1000) + 14,
          undefined,
          certificate,
        );
        assert.equal((await call("presence", owner, packet)).status, 200);
      };
      await phoneLease();
      assert.equal((await discovered)[0].data, "changed/" + secondBox);
      const renewal = message();
      await phoneLease();
      assert.equal((await renewal)[0].data, "presence/" + secondBox);
      const incoming = message();
      const hinted = nextHint();
      const wire = await makeEnvelope();
      const envelope = await signed("deposit", owner, {
        certificate,
        event: wire,
      });
      assert.equal((await call("deposit", owner, envelope)).status, 201);
      assert.equal((await incoming)[0].data, "mail/" + secondBox);
      assert.equal((await hinted)[0].data, "inbox/" + secondBox);
      {
        const frame = (await pushed)[0].data;
        const {push} = JSON.parse(frame);
        assert.equal(push.event, wire);
        assert.equal(push.ingress, "local");
        assert.equal(push.mailbox, secondBox);
        const lifetime = new AbortController();
        const notices = [];
        const acceptFrame = attachOfficeSession(remote, pushProof, pushSocket, lifetime.signal,
          () => assert.fail("valid push closed the socket"), undefined, box => notices.push(box));
        acceptFrame(frame);
        assert.deepEqual(notices, [secondBox]);
        const before = calls.length;
        const page = await mailRequest(remote, signingSibling, owner, secondBox, "read", push.after);
        assert.deepEqual(page, {items:[{id: wire.slice(0,64), cursor:push.cursor, event:wire}], more:false});
        assert.equal(calls.length, before, "contiguous pushes require no round trip");
        acceptFrame(JSON.stringify({ push: {...push, after:push.cursor, cursor:push.cursor+2} }));
        const repaired = await mailRequest(remote, signingSibling, owner, secondBox, "read", push.after);
        assert.ok(calls.length > before && repaired.items.some(item => item.event === wire),
          "a missing predecessor requires the authenticated page");
        lifetime.abort();
        pushSocket.close();
      }
      inboxSocket.close();
      assert.deepEqual((await query()).mailboxes, [secondBox]);
      const revoked = message();
      mailbox = old;
      const victim = "44".repeat(32);
      assert.equal(
        (await call("revoke", owner, { device: victim }, true)).status,
        200,
      );
      assert.equal((await revoked)[0].data, "changed");
      wake.close();
      // A reconnected inventory socket must agree with HTTPS and return
      // verifiable denial notices.
      const snapshot = await query();
      const ticket = await mailProof(
        remote,
        { signing: transport },
        owner,
        control,
        "presence-bridge",
        '{"subscribe":true}',
      );
      ticket.directional = true;
      const upgrade = await runtime.dispatchFetch(
        "https://office.test/v1/wake",
        {
          headers: {
            Upgrade: "websocket",
            "Sec-WebSocket-Protocol":
              "mt-mail-v2, " +
              Buffer.from(JSON.stringify(ticket)).toString("base64url"),
          },
        },
      );
      assert.equal(upgrade.status, 101);
      const inventory = upgrade.webSocket;
      const controller = new AbortController();
      const sessionOffice = { ...remote, lifetimeSignal: controller.signal };
      const receive = attachOfficeSession(
        sessionOffice,
        ticket,
        inventory,
        controller.signal,
        () => controller.abort(),
      );
      function receiveInventory(event) {
        if (event.data.startsWith("{")) receive(event.data);
      }
      inventory.addEventListener("message", receiveInventory);
      inventory.accept();
      const before = calls.length;
      let listing;
      try {
        listing = await query(sessionOffice);
        assert.deepEqual(listing, snapshot);
        assert.equal(calls.length, before, "inventory and its fresh proof reuse the authorized socket");
        inventory.removeEventListener("message", receiveInventory);
        let id = 1;
        async function socketRequest(action, body, status) {
          id++;
          const frame = once(inventory, "message", {
            signal: AbortSignal.timeout(5000),
          });
          inventory.send(JSON.stringify({ id, action, body }));
          const answer = JSON.parse((await frame)[0].data);
          assert.equal(answer.id, id);
          assert.equal(answer.status, status);
          return answer.value;
        }
        const proofFor = (box, action, payload) =>
          mailProof(remote, { signing: transport }, owner, box, action, payload);
        const discover = await proofFor(
          control,
          "presence-bridge",
          '{"discover":true}',
        );
        await socketRequest("presence-bridge", discover, 200);
        await socketRequest("presence-bridge", discover, 403);
        const read = await proofFor(secondBox, "read", 0);
        const unknown = "4d544633" + "d1".repeat(28);
        await socketRequest("read", { ...read, mailbox: unknown }, 403);
        const page = await socketRequest("read", read, 200);
        assert.ok(page.items.some((item) => item.event === wire));
        await socketRequest("read", read, 403);
        await socketRequest("read", await proofFor(unknown, "read", 0), 403);
        const leaseScope = await proofFor(secondBox, "presence-bridge", "{}");
        const offered = await socketRequest("challenge", {
          account: owner, device: leaseScope.device, mailbox: secondBox, client: "ef".repeat(32),
        }, 200);
        assert.equal(offered.bridgePresence, 1);
        await socketRequest("presence-bridge", leaseScope, 200);
        await socketRequest("presence-bridge", leaseScope, 403);
        await socketRequest("presence-bridge", await proofFor(unknown, "presence-bridge", "{}"), 403);
        const closed = once(inventory, "close", {
          signal: AbortSignal.timeout(5000),
        });
        inventory.send(
          JSON.stringify({
            id: id + 1,
            action: "read",
            body: { ...read, device: victim },
          }),
        );
        assert.equal((await closed)[0].code, 1008);
      } finally {
        controller.abort();
        inventory.close();
      }
      const notice = listing.denied.find((x) => x.device === victim);
      assert.ok(
        await crypto.subtle.verify(
          "Ed25519",
          nodeKeys.publicKey,
          bytes(notice.signature, 64),
          text(["mesh-talk-office-deny-v1", owner, victim].join("\n")),
        ),
      );
      if (process.env.MESH_TALK_NODE) {
        const { spawn } = await import("node:child_process");
        const { createServer } = await import("node:net");
        const port = createServer().listen(0, "127.0.0.1");
        await once(port, "listening");
        const http = port.address().port;
        await new Promise((done) => port.close(done));
        localUrl = "http://127.0.0.1:" + http;
        const save = (name, data) =>
          writeFile(pathJoin(dir, name), JSON.stringify(data), { mode: 0o600 });
        await save("rules.json", [
          { role: "account", account: owner },
          { role: "account-bridge", account: owner, device: transportKey },
          { role: "revocation-source", account: owner, key: owner },
        ]);
        await save("key.json", {
          publicKey: transportKey,
          pkcs8: await raw("pkcs8", transport.privateKey),
        });
        let originalReceipt;
        for (let attempt = 0; attempt < 2; attempt++) {
          const child = spawn(
            process.env.MESH_TALK_NODE,
            [
              "--name",
              "Test",
              "--keystore",
              pathJoin(dir, "relay/device"),
              "--password",
              "temporary",
              "--post-office",
              "--port",
              "0",
              "--discovery-port",
              "0",
              "--office-http-port",
              String(http),
              ...(publicProfile ? ["--office-http-public"] : []),
              "--office-http-grants",
              pathJoin(dir, "rules.json"),
              "--pwa-origin",
              "https://native.test",
            ],
            { stdio: ["ignore", "pipe", "inherit"] },
          );
          const exited = once(child, "exit");
          try {
            const post = (action, body) =>
              originalFetch(localUrl + "/v1/" + action, {
                method: "POST",
                headers: { "Content-Type": "application/json" },
                body: JSON.stringify(body),
              });
            let identity;
            for (let i = 0; i < 100 && !identity; i++) {
              try {
                identity = await (
                  await post("identity", { client: "11".repeat(32) })
                ).json();
              } catch {
                await new Promise((r) => setTimeout(r, 100));
              }
            }
            assert.ok(identity);
            const local = {
              url: "https://native.test",
              key: identity.publicKey,
            };
            await save("ac.json", {
              discover: true,
              account: owner,
              remote,
              local,
              cursorFile: "offset",
              keyFile: "key.json",
            });
            const openBridge = async (bridge) => {
              const { WebSocket } = await import("ws");
              const ticket = await mailProof(local, bridge, owner, control, "presence-bridge", '{"subscribe":true}');
              ticket.directional = true;
              const socket = new WebSocket(localUrl.replace("http:", "ws:") + "/v1/wake",
                ["mt-mail-v2", Buffer.from(JSON.stringify(ticket)).toString("base64url")]);
              const receive = async () => String((await once(socket, "message", {
                signal: AbortSignal.timeout(5000),
              }))[0]);
              const rpc = async (id, action, body) => {
                const reply = receive();
                socket.send(JSON.stringify({ id, action, body }));
                const answer = JSON.parse(await reply);
                assert.equal(answer.id, id);
                return answer;
              };
              return { socket, receive, rpc };
            };
            const forged = { ...notice, device: pub };
            assert.equal((await post("deny", forged)).status, 403);
            const denied = () =>
              post("challenge", {
                account: owner,
                device: pub,
                certificate,
                mailbox: secondBox,
              });
            if (attempt === 0) {
              assert.equal((await denied()).status, 200);
              if (publicProfile) {
                const bridge = { signing: transport };
                for (const [action, value] of [["read", 0], ["deposit", Buffer.from(wire, "hex")]]) {
                  const proof = await mailProof(local, bridge, owner, secondBox, action, value);
                  assert.equal((await post(action, proof)).status, 403);
                }
                assert.deepEqual((await query(local)).mailboxes, []);
                const { socket, receive, rpc } = await openBridge(bridge);
                try {
                  assert.equal(await receive(), "heartbeat-v1");
                  const missing = await mailProof(local, bridge, owner, secondBox, "read", 0);
                  assert.equal((await rpc(5, "read", missing)).status, 403);
                  const admitted = { signing: device, certificate: { signature: bytes(certificate, 64) } };
                  const discovery = receive();
                  await mailRequest(local, admitted, owner, secondBox, "deposit", Buffer.from(wire, "hex"));
                  assert.equal(await discovery, "changed/" + secondBox);
                  const discover = await mailProof(local, bridge, owner, control, "presence-bridge", '{"discover":true}');
                  const inventory = await rpc(1, "presence-bridge", discover);
                  assert.equal(inventory.status, 200);
                  assert.deepEqual(inventory.value.mailboxes, [secondBox]);
                  assert.equal((await rpc(2, "presence-bridge", discover)).status, 403);
                  const read = await mailProof(local, bridge, owner, secondBox, "read", 0);
                  assert.equal((await rpc(3, "read", read)).value.items[0].event, wire);
                  const duplicate = await mailProof(local, bridge, owner, secondBox, "deposit", Buffer.from(wire,"hex"));
                  assert.equal((await rpc(4, "deposit", duplicate)).value.id, wire.slice(0,64));
                  const exchange = (packet) =>
                    mailRequest(local, admitted, owner, old, "presence", packet);
                  const expired = await announce(owner, Math.floor(Date.now()/1000)-1, undefined, certificate);
                  await assert.rejects(exchange(expired.packet));
                  assert.deepEqual((await query(local)).mailboxes, [secondBox]);
                  const request = await announce(owner, Math.floor(Date.now()/1000)+14, undefined, certificate);
                  const newRoute = receive();
                  assert.deepEqual(await exchange(request.packet), {});
                  assert.equal(await newRoute, "changed/" + old);
                  const renewal = receive();
                  await exchange(request.packet);
                  assert.equal(await renewal, "presence/" + old);
                  const lookup = () => mailRequest(local, bridge, owner, old, "presence-bridge", "{}");
                  assert.equal((await lookup()).packet, request.packet);
                  const closed = once(socket, "close", { signal: AbortSignal.timeout(5000) });
                  socket.send(JSON.stringify({ id: 6, action: "read", body: { ...read, account: roots[1] } }));
                  await closed;
                } finally {
                  socket.close();
                }
              }
              await runBridge(pathJoin(dir, "ac.json"), false);
              const page = await mailRequest(
                local,
                { signing: transport },
                owner,
                secondBox,
                "read",
                0,
              );
              assert.deepEqual(
                page.items.map((x) => x.event),
                [wire],
              );
              const { WebSocket } = await import("ws");
              const phone = {
                signing: device,
                certificate: { signature: bytes(certificate, 64) },
              };
              const prove = (action, value) =>
                mailProof(local, phone, owner, secondBox, action, value);
              const contacts = async (body) =>
                post("directory", await prove("directory", JSON.stringify(body)));
              assert.equal((await contacts({ revision: 2, data: "sealed" })).status, 200);
              assert.deepEqual(await (await contacts({ revision: 1, data: "stale" })).json(),
                { revision: 2, data: "sealed" });
              // Exercise the real native upgrade with a full signed watch set.
              // The pre-existing mail in the final slot must wake the phone.
              const watches = Array.from({ length: 2047 }, (_, i) =>
                "4d544633" + (256 + i).toString(16).padStart(56, "0"));
              watches.push(secondBox);
              await assert.rejects(mailProof(
                { ...local, inbox: async () => [...watches, "4d544633" + "bc".repeat(28)] },
                phone, owner, old, "events", '{"subscribe":true}',
              ), /Inbox watch capacity exceeded/);
              const altered = await mailProof(
                { ...local, inbox: async () => watches }, phone, owner, old,
                "events", '{"subscribe":true}',
              );
              altered.watchFrame[0] ^= 1;
              const invalid = new WebSocket(
                localUrl.replace("http:", "ws:") + "/v1/events",
                ["mt-mail-v2", Buffer.from(JSON.stringify(altered)).toString("base64url")],
                { origin: "https://native.test" },
              );
              const leaked = [];
              try {
                invalid.once("open", () => invalid.send(altered.watchFrame));
                invalid.on("message", data => leaked.push(String(data)));
                await once(invalid, "close", { signal: AbortSignal.timeout(5000) });
                assert.deepEqual(leaked, []);
              } finally {
                invalid.terminate();
              }
              const watchProof = await mailProof(
                { ...local, inbox: async () => watches }, phone, owner, old,
                "events", '{"subscribe":true}',
              );
              assert.match(watchProof.packet, /^inbox-v2\//);
              assert.equal(watchProof.watchFrame.length, 2048 * 28);
              const encoded = Buffer.from(JSON.stringify(watchProof)).toString("base64url");
              assert.ok(encoded.length < 4096);
              const watcher = new WebSocket(
                localUrl.replace("http:", "ws:") + "/v1/events",
                ["mt-mail-v2", encoded], { origin: "https://native.test" },
              );
              watcher.once("open", () => watcher.send(watchProof.watchFrame));
              const received = [];
              try {
                await new Promise((resolve, reject) => {
                  const timeout = setTimeout(() => reject(Error("Missing inbox catch-up")), 5000);
                  watcher.on("error", reject);
                  watcher.on("message", data => {
                    received.push(String(data));
                    if (received.length === 2) {
                      clearTimeout(timeout);
                      resolve();
                    }
                  });
                });
                assert.deepEqual(received, ["heartbeat-v1", "inbox/" + secondBox]);
              } finally {
                watcher.terminate();
              }
              const ticket = await prove("events", '{"subscribe":true}');
              const client = new WebSocket(
                localUrl.replace("http:", "ws:") + "/v1/events",
                [
                  "mt-mail-v2",
                  Buffer.from(JSON.stringify(ticket)).toString("base64url"),
                ],
                { origin: "https://native.test" },
              );
              const frame = async () =>
                String(
                  (
                    await once(client, "message", {
                      signal: AbortSignal.timeout(5000),
                    })
                  )[0],
                );
              try {
                assert.equal(await frame(), "heartbeat-v1");
                assert.equal(client.protocol, "mt-mail-v2");
                const rpc = async (id, action, body) => {
                  const response = frame();
                  client.send(JSON.stringify({ id, action, body }));
                  const answer = JSON.parse(await response);
                  assert.equal(answer.id, id);
                  return answer;
                };
                if (publicProfile) {
                  const write = await prove("directory", JSON.stringify({ revision: 3, data: "new sealed" }));
                  assert.equal((await rpc(15, "directory", write)).status, 200);
                  assert.equal((await rpc(16, "directory", write)).status, 403);
                  const latest = await prove("directory", '{"revision":0}');
                  assert.deepEqual((await rpc(17, "directory", latest)).value,
                    { revision: 3, data: "new sealed" });
                  assert.deepEqual(await (await contacts({ revision: 0 })).json(),
                    { revision: 3, data: "new sealed" });
                  const lease = await leasePacket(owner, Math.floor(Date.now()/1000)+14, undefined, secondBox);
                  const renewal = await prove("presence", lease);
                  assert.equal((await rpc(18, "presence", renewal)).status, 200);
                  assert.equal((await rpc(19, "presence", renewal)).status, 403);
                  const receive = (overrides) => prove("live", JSON.stringify({
                    peer: "aa".repeat(32), visit: "bb".repeat(32),
                    expires: Date.now() + 15000, listen: true, ...overrides,
                  }));
                  const permit = await receive();
                  assert.equal((await post("live", permit)).status, 404);
                  assert.equal((await rpc(10, "live", permit)).status, 200);
                  assert.equal((await rpc(11, "live", permit)).status, 403);
                  for (const invalid of [{ expires: Date.now() - 1 }, { peer: pub }, { extra: 1 }]) {
                    assert.equal((await rpc(12, "live", await receive(invalid))).status, 400);
                  }
                  const unanswered = await receive({ listen: "answer" });
                  assert.equal((await rpc(13, "live", unanswered)).status, 409);
                  const uninvited = await receive({ listen: undefined, sealed: "aa" });
                  assert.equal((await rpc(14, "live", uninvited)).status, 409);
                }
                const read = await prove("read", 0);
                const result = await rpc(1, "read", read);
                assert.equal(result.status, 200);
                assert.equal(result.value.items[0].event, wire);
                assert.equal((await rpc(2, "read", read)).status, 403);
                const receipt = await rpc(
                  3,
                  "deposit",
                  await prove("deposit", bytes(wire, wire.length / 2)),
                );
                assert.equal(receipt.status, 200);
                assert.equal(receipt.value.id, wire.slice(0, 64));
                originalReceipt = receipt.value;
                const ended = once(client, "close", {
                  signal: AbortSignal.timeout(5000),
                });
                client.send(
                  JSON.stringify({
                    id: 4,
                    action: "read",
                    body: { ...read, mailbox: old },
                  }),
                );
                await ended;
              } finally {
                client.terminate();
              }
              const route = await transfer(
                {
                  account: owner,
                  mailbox: secondBox,
                  local,
                  remote,
                  discover: true,
                  presence: true,
                },
                { signing: transport },
                pathJoin(dir, "offset." + secondBox),
                false,
              );
              // Drain the pre-restart envelope before measuring a live echo.
              await route.round(bridgeWork("local"));
              mailbox = secondBox;
              const fresh = await signed("deposit", owner, {
                certificate,
                event: await makeEnvelope(),
              });
              assert.equal((await call("deposit", owner, fresh)).status, 201);
              mailbox = old;
              calls.length = 0;
              await route.round(bridgeWork("mail"));
              assert.deepEqual(
                calls.filter((x) => /read|deposit|presence/.test(x)),
                ["office.test/v1/read", "native.test/v1/deposit"],
              );
              calls.length = 0;
              await route.round(bridgeWork("local"));
              assert.deepEqual(
                calls.filter((x) => /read|deposit|presence/.test(x)),
                ["native.test/v1/read"],
              );
              calls.length = 0;
              await route.round(bridgeWork("presence"));
              assert.ok(!calls.some((x) => /read|deposit/.test(x)));
              const answer = await makeEnvelope();
              await mailRequest(
                local,
                { signing: transport },
                owner,
                mailbox,
                "deposit",
                Buffer.from(answer, "hex"),
              );
              const another = await signed("deposit", owner, {
                certificate,
                event: await makeEnvelope(),
              });
              assert.equal((await call("deposit", owner, another)).status, 201);
              await runBridge(pathJoin(dir, "ac.json"), false);
              const before = await mailRequest(
                remote,
                { signing: transport },
                owner,
                mailbox,
                "read",
                0,
              );
              assert.ok(!before.items.some((x) => x.event === answer));
              const reply = await makeEnvelope();
              await mailRequest(
                local,
                { signing: transport },
                owner,
                mailbox,
                "deposit",
                Buffer.from(reply, "hex"),
              );
              await runBridge(pathJoin(dir, "ac.json"), false);
              const after = await mailRequest(
                remote,
                { signing: transport },
                owner,
                mailbox,
                "read",
                0,
              );
              assert.equal(
                after.items.filter((x) => x.event === reply).length,
                1,
              );
              const cursorFile = pathJoin(dir, "offset." + secondBox);
              const cursorBeforeStop = JSON.parse(await readFile(cursorFile));
              mailbox = secondBox;
              const lateEvent = await makeEnvelope();
              mailbox = old;
              await mailRequest(
                local,
                { signing: transport },
                owner,
                secondBox,
                "deposit",
                Buffer.from(lateEvent, "hex"),
              );
              const admitted = Promise.withResolvers();
              const release = Promise.withResolvers();
              const watchStarted = Promise.withResolvers();
              const stop = new AbortController();
              const fetchOffice = globalThis.fetch;
              const originalWebSocket = globalThis.WebSocket;
              let watchStopped = false;
              globalThis.WebSocket = class {
                constructor() {
                  watchStarted.resolve();
                }
                close() {
                  watchStopped = true;
                }
              };
              globalThis.fetch = async (url, init) => {
                const parsed = new URL(url);
                const receipt = await fetchOffice(url, init);
                if (
                  parsed.hostname === "office.test" &&
                  parsed.pathname === "/v1/deposit" &&
                  JSON.parse(init.body).event === lateEvent
                ) {
                  assert.equal(receipt.status, 201);
                  admitted.resolve();
                  await release.promise;
                }
                return receipt;
              };
              let retired = false;
              const watching = runBridge(
                pathJoin(dir, "ac.json"),
                true,
                stop.signal,
              ).finally(() => {
                retired = true;
              });
              // Hold the confirmed destination write after custody but before
              // returning the receipt to the cursor owner.
              try {
                await Promise.race([
                  Promise.all([admitted.promise, watchStarted.promise]),
                  watching.then(() => assert.fail("Bridge retired before custody")),
                  once(AbortSignal.timeout(12000), "abort")
                    .then(() => assert.fail("Bridge did not reach held custody")),
                ]);
                stop.abort();
                await new Promise((resolve) => setImmediate(resolve));
                assert.equal(watchStopped, true);
                assert.equal(retired, false);
                await assert.rejects(
                  runBridge(pathJoin(dir, "ac.json"), false),
                  /bridge cursor writer lock/,
                );
              } finally {
                stop.abort();
                release.resolve();
                try {
                  await watching;
                } finally {
                  globalThis.fetch = fetchOffice;
                  globalThis.WebSocket = originalWebSocket;
                }
              }
              assert.deepEqual(JSON.parse(await readFile(cursorFile)), cursorBeforeStop);
              await runBridge(pathJoin(dir, "ac.json"), false);
              assert.ok(JSON.parse(await readFile(cursorFile)).outbound > cursorBeforeStop.outbound);
              const recovered = await mailRequest(
                remote,
                { signing: transport },
                owner,
                secondBox,
                "read",
                0,
              );
              assert.equal(recovered.items.filter((x) => x.event === lateEvent).length, 1);
              await call("revoke", owner, {}, true);
              await runBridge(pathJoin(dir, "ac.json"), false);
            } else {
              // Read before retrying so a new deposit cannot hide lost custody.
              const bridge = { signing: transport };
              const read = () =>
                mailRequest(local, bridge, owner, secondBox, "read", 0);
              if (publicProfile) {
                const inventory = await query(local);
                assert.deepEqual(inventory.mailboxes.sort(), [old, secondBox].sort());
                const exclusion = inventory.denied.find((entry) => entry.device === pub);
                const officeKey = await crypto.subtle.importKey(
                  "raw", bytes(identity.publicKey, 32), "Ed25519", false, ["verify"],
                );
                assert.ok(await crypto.subtle.verify(
                  "Ed25519", officeKey, bytes(exclusion.signature, 64),
                  text(["mesh-talk-office-deny-v1", owner, pub].join("\n")),
                ));
                const { socket, receive, rpc } = await openBridge(bridge);
                try {
                  assert.equal(await receive(), "heartbeat-v1");
                  const proof = await mailProof(local, bridge, owner, control, "presence-bridge", '{"discover":true}');
                  const reply = await rpc(1, "presence-bridge", proof);
                  assert.deepEqual(reply.value.mailboxes.sort(), inventory.mailboxes);
                  const page = await rpc(2, "read", await mailProof(local, bridge, owner, secondBox, "read", 0));
                  assert.equal(page.value.items[0].event, wire);
                } finally {
                  socket.close();
                }
              }
              const retained = await read();
              assert.deepEqual(
                retained.items
                  .filter((item) => item.event === wire)
                  .map((item) => item.cursor),
                [originalReceipt.cursor],
              );
              const retry = await mailRequest(
                local,
                bridge,
                owner,
                secondBox,
                "deposit",
                Buffer.from(wire, "hex"),
              );
              assert.deepEqual(retry, originalReceipt);
              assert.deepEqual(await read(), retained);
            }
            assert.equal((await denied()).status, 403);
          } finally {
            if (child.exitCode === null) child.kill();
            await exited;
          }
        }
        console.log(
          "Passed account bridge, new mailbox, prior mail exclusion, reply and durable native denial",
          publicProfile ? "with public custody" : "with LAN custody",
        );
      }
    } finally {
      globalThis.fetch = originalFetch;
      await runtime.dispose();
      await rm(dir, { recursive: true, force: true });
      runtime = start();
      assert.equal((await call("grant", owner, accountRule, true)).status, 200);
      for (const account of roots.slice(0, 2))
        assert.equal(
          (await call("grant", account, { role: "bridge" }, true)).status,
          200,
        );
    }
    for (const box of [mailbox, secondBox]) {
      const challenge = await call("challenge", owner, {
        certificate,
        mailbox: box,
      });
      assert.equal((await challenge.json()).accountAccess, true);
      assert.equal(
        (await call("challenge", owner, { mailbox: box })).status,
        403,
      );
      assert.equal(
        (
          await call("challenge", owner, {
            certificate,
            mailbox: box,
            device: "ff".repeat(32),
          })
        ).status,
        403,
      );
    }
    await runtime.dispose();
    runtime = start();
    const validRead = await signed("read", owner, { certificate, after: 0 });
    assert.equal((await call("read", owner, validRead)).status, 200);
    const otherRead = await signed("read", owner, {
      certificate,
      after: 0,
      mailbox: secondBox,
    });
    assert.equal((await call("read", owner, otherRead)).status, 200);
    const interrupted = await signed("read", owner, { certificate, after: 0 });
    assert.equal((await call("revoke", owner, accountRule, true)).status, 200);
    assert.equal((await call("read", owner, interrupted)).status, 403);
    assert.equal(
      (await call("challenge", owner, { certificate, mailbox: secondBox }))
        .status,
      403,
    );
    const bridge = { role: "bridge", device: "12".repeat(32) };
    assert.equal((await call("grant", owner, bridge, true)).status, 200);
    assert.equal((await call("challenge", owner, { certificate })).status, 403);
    assert.equal(
      (await call("grant", owner, { ...bridge, acceptPaired: true }, true))
        .status,
      200,
    );
    for (const invalid of [
      {},
      { certificate: "01".repeat(64) },
      { certificate, mailbox: "4d544633" + "11".repeat(28) },
      { certificate, device: "02".repeat(32) },
    ])
      assert.equal((await call("challenge", owner, invalid)).status, 403);
    const readProof = await signed("read", owner, { certificate, after: 0 });
    assert.equal((await call("read", owner, readProof)).status, 200);
    const beforeRevoke = await signed("read", owner, {
      certificate,
      after: 0,
    });
    assert.equal(
      (await call("revoke", owner, { device: bridge.device }, true)).status,
      200,
    );
    assert.equal((await call("read", owner, beforeRevoke)).status, 403);
    assert.equal(
      (await call("grant", owner, { ...bridge, acceptPaired: true }, true))
        .status,
      200,
    );
    assert.equal((await call("grant", owner, accountRule, true)).status, 200);
    assert.equal((await call("revoke", owner, {}, true)).status, 200);
    assert.equal(
      (await call("challenge", owner, { certificate, mailbox: secondBox }))
        .status,
      403,
    );
    assert.equal((await call("revoke", owner, accountRule, true)).status, 200);
    await runtime.dispose();
    // Exercise the real browser proof on the second configured origin.
    const preview = "https://preview.example.org";
    const published = "https://example.org";
    runtime = start(preview + "," + published);
    assert.equal((await call("challenge", owner, { certificate })).status, 403);
    assert.equal(
      (await call("grant", owner, { role: "device", certificate }, true))
        .status,
      200,
    );
    const directory = async (body) =>
      call(
        "directory",
        owner,
        await signed("directory", owner, {
          certificate,
          packet: JSON.stringify(body),
        }),
      );
    assert.equal(
      (await directory({ revision: 2, data: "sealed" })).status,
      200,
    );
    assert.equal((await directory({ revision: 1, data: "old" })).status, 200);
    assert.deepEqual(await (await directory({ revision: 0 })).json(), {
      revision: 2,
      data: "sealed",
    });
    assert.equal((await (await directory({ revision: 2 })).json()).data, null);
    async function mobileProof(op, response) {
      return signed("mobile", owner, {
        certificate,
        packet: JSON.stringify({ op, response }),
      });
    }
    const browserMobile = (proof, site = published) =>
      call("mobile", owner, proof, false, admin, site);
    assert.equal((await call("mobile", owner, await mobileProof("status"))).status, 403);
    assert.equal((await browserMobile(await mobileProof("status"), preview)).status, 200);
    const mobileStatus = await mobileProof("status");
    const status = await browserMobile(mobileStatus);
    assert.equal(status.status, 200);
    assert.deepEqual(await status.json(), {
      version: 1,
      passkeys: true,
      pushKey: push ? pubKey : null,
      id: null,
      enabled: false,
    });
    assert.equal((await browserMobile(mobileStatus)).status, 403);
    const register = await browserMobile(await mobileProof("register"));
    assert.match((await register.json()).challenge, /^[a-zA-Z0-9_-]{43}$/);
    assert.equal(
      (await browserMobile(await mobileProof("register", {}))).status,
      403,
    );
    assert.equal(
      (await browserMobile(await mobileProof("subscribe"))).status,
      400,
    );
    if (process.env.PWA_TEST_AUTHENTICATOR === "1") {
      const { checkMobile } =
        await import("../../scripts/validation/pwa-mobile.mjs");
      await checkMobile(async (data, expected = 200) => {
        const packet = JSON.stringify(data);
        const result = await browserMobile(
          await signed("mobile", owner, { packet, certificate }),
        );
        assert.equal(result.status, expected, data.op);
        if (expected !== 200) return;
        return result.json();
      });
    }
    const now = Math.floor(Date.now() / 1000);
    async function subscribe(
      events = false,
      also,
      protocol = "mt-mail-v2",
    ) {
      const proof = {
        account: owner,
        device: pub,
        mailbox,
        also,
        ...(await signed(events ? "events" : "presence-bridge", owner, {
          packet: '{"subscribe":true}',
        })),
      };
      return (origin = "https://example.org") =>
        runtime.dispatchFetch(
          "https://office.test/v1/" + (events ? "events" : "wake"),
          {
            headers: {
              ...(events ? { Origin: origin } : {}),
              Upgrade: "websocket",
              "Sec-WebSocket-Protocol":
                protocol +
                ", " +
                Buffer.from(JSON.stringify(proof)).toString("base64url"),
            },
          },
        );
    }
    assert.equal((await (await subscribe())()).status, 403);
    const phone = { device, pub };
    device = await crypto.subtle.generateKey("Ed25519", false, [
      "sign",
      "verify",
    ]);
    pub = hex(
      new Uint8Array(await crypto.subtle.exportKey("raw", device.publicKey)),
    );
    const listener = pub;
    assert.equal(
      (await call("grant", owner, { role: "bridge" }, true)).status,
      200,
    );
    const sender = { device, pub };
    ({ device, pub } = phone);
    const original = mailbox;
    mailbox = "4d544633" + "7a".repeat(28);
    assert.equal(
      (await call("grant", owner, { role: "device", certificate }, true))
        .status,
      200,
    );
    const extra = {
      account: owner,
      device: pub,
      mailbox,
      ...(await signed("events", owner, { packet: '{"subscribe":true}' })),
    };
    const other = await makeEnvelope();
    mailbox = original;
    assert.equal(
      (await (await subscribe(true, [{ ...extra, device: listener }]))())
        .status,
      403,
    );
    assert.equal(
      (await (await subscribe(true, [extra], "mt-wake-v1"))()).status,
      403,
    );
    // Separate module instances model two independent foreground installations.
    {
      const before = globalThis.fetch;
      const sessions = [];
      globalThis.fetch = async (url, init) => {
        assert.ok(["/v1/identity", "/v1/challenge"].includes(url.pathname));
        return runtime.dispatchFetch(url.href, init);
      };
      try {
        for (const name of ["caller", "callee"]) {
          device = await crypto.subtle.generateKey("Ed25519", false, [
            "sign",
            "verify",
          ]);
          pub = hex(
            new Uint8Array(
              await crypto.subtle.exportKey("raw", device.publicKey),
            ),
          );
          const certificate = hex(
            new Uint8Array(
              await crypto.subtle.sign(
                "Ed25519",
                nodeKeys.privateKey,
                join(
                  text("mesh-talk-device-cert-v1"),
                  bytes(owner, 32),
                  bytes(pub, 32),
                ),
              ),
            ),
          );
          assert.equal(
            (await call("grant", owner, { role: "device", certificate }, true))
              .status,
            200,
          );
          const api = await import(
            "../../packages/web-protocol/office-request.js?" + name
          );
          const upgrade = await (await subscribe(true))();
          assert.equal(upgrade.status, 101);
          const socket = upgrade.webSocket;
          const opened = once(socket, "message", {
            signal: AbortSignal.timeout(5000),
          });
          socket.accept();
          assert.equal((await opened)[0].data, "heartbeat-v1");
          const controller = new AbortController();
          const onFrame = api.attachOfficeSession(
            remote,
            { account: owner, device: pub, mailbox },
            socket,
            controller.signal,
            () => controller.abort(),
          );

          sessions.push({
            socket,
            controller,
            pub,
            onFrame,
            request: api.liveRequest.bind(
              null,
              remote,
              { signing: device },
              owner,
              mailbox,
            ),
          });
        }
        const [a, b] = sessions;
        const visit = "1c".repeat(32),
          sealed = crypto.getRandomValues(new Uint8Array(128));
        const expired = await signed("live", owner, {
          packet: JSON.stringify({
            peer: a.pub,
            visit,
            expires: Date.now() - 1,
            listen: true,
          }),
        });
        const refused = once(b.socket, "message", {
          signal: AbortSignal.timeout(5000),
        });
        b.socket.send(
          JSON.stringify({
            id: 99,
            action: "live",
            body: { device: pub, account: owner, mailbox, ...expired },
          }),
        );
        assert.equal(JSON.parse((await refused)[0].data).status, 400);
        for (const { socket, onFrame } of sessions)
          socket.addEventListener("message", ({ data }) => onFrame(data));
        const delivered = Promise.withResolvers();
        await assert.rejects(
          a.request(b.pub, visit, sealed),
          /route unavailable/,
        );
        await b.request(a.pub, visit, delivered.resolve);
        await assert.rejects(
          a.request(b.pub, "ef".repeat(32), sealed),
          /route unavailable/,
        );
        await a.request(b.pub, visit, sealed);
        const timeout = AbortSignal.timeout(5000);
        timeout.addEventListener(
          "abort",
          () => delivered.reject(timeout.reason),
          { once: true },
        );
        assert.deepEqual(await delivered.promise, sealed);
        await assert.rejects(
          a.request(b.pub, visit, sealed),
          /route unavailable/,
        );
        assert.equal((await call("live", owner)).status, 404);
        let received = false;
        const nextVisit = "e1".repeat(32);
        await b.request(a.pub, nextVisit, () => {
          received = true;
        });
        await b.onFrame(
          JSON.stringify({
            live: {
              device: a.pub,
              account: owner,
              mailbox,
              nonce: "00".repeat(32),
              signature: "00".repeat(64),
              packet: JSON.stringify({
                peer: b.pub,
                visit: nextVisit,
                expires: Date.now() + 10000,
                sealed: hex(sealed),
              }),
            },
          }),
        );
        assert.equal(b.controller.signal.aborted, true);
        assert.equal(received, false);
        const closed = once(a.socket, "close", {
          signal: AbortSignal.timeout(5000),
        });
        assert.equal((await call("revoke", owner, {}, true)).status, 200);
        assert.equal((await closed)[0].code, 1008);
        a.controller.abort();
        await assert.rejects(
          a.request(b.pub, visit, sealed),
          /No live office session/,
        );
      } finally {
        for (const { socket, controller } of sessions) {
          controller.abort();
          socket.close();
        }
        globalThis.fetch = before;
        ({ device, pub } = phone);
      }
    }
    // The native client presents its device certificate on every scope.
    // Rejected origins and missing credentials cannot consume the good grant.
    const nativeProof = {
      account: owner,
      device: pub,
      mailbox,
      ...(await signed("events", owner, { packet: '{"subscribe":true}', certificate })),
    };
    const desktop = (proof, headers = {}) =>
      runtime.dispatchFetch("https://office.test/v1/device-events", {
        headers: {
          ...headers,
          Upgrade: "websocket",
          "Sec-WebSocket-Protocol":
            "mt-mail-v2, " + Buffer.from(JSON.stringify(proof)).toString("base64url"),
        },
      });
    assert.equal((await desktop(nativeProof, { Origin: "https://example.org" })).status, 403);
    assert.equal((await desktop({ ...nativeProof, certificate: undefined })).status, 403);
    const nativeSession = await desktop(nativeProof);
    assert.equal(nativeSession.status, 101);
    const nativeHello = once(nativeSession.webSocket, "message", {
      signal: AbortSignal.timeout(5000),
    });
    nativeSession.webSocket.accept();
    assert.equal((await nativeHello)[0].data, "heartbeat-v1");
    assert.equal((await desktop(nativeProof)).status, 403);
    nativeSession.webSocket.close();
    const combined = await (await subscribe(true, [extra]))();
    assert.equal(combined.status, 101);
    const combinedSocket = combined.webSocket;
    const helloMulti = once(combinedSocket, "message", {
      signal: AbortSignal.timeout(5000),
    });
    combinedSocket.accept();
    assert.equal((await helloMulti)[0].data, "heartbeat-v1");
    // A separate authorized writer must wake the correct additional mailbox.
    mailbox = extra.mailbox;
    ({ device, pub } = sender);
    assert.equal(
      (await call("grant", owner, { role: "bridge" }, true)).status,
      200,
    );
    // A grant change closes existing subscriptions. Reauthorize the complete set.
    ({ device, pub } = phone);
    Object.assign(
      extra,
      await signed("events", owner, { packet: '{"subscribe":true}' }),
    );
    mailbox = original;
    const renewed = await (await subscribe(true, [extra]))();
    const second = renewed.webSocket;
    const greetingMulti = once(second, "message", {
      signal: AbortSignal.timeout(5000),
    });
    second.accept();
    await greetingMulti;
    const changedMulti = once(second, "message", {
      signal: AbortSignal.timeout(5000),
    });
    mailbox = extra.mailbox;
    ({ device, pub } = sender);
    assert.equal(
      (
        await call(
          "deposit",
          owner,
          await signed("deposit", owner, { event: other }),
        )
      ).status,
      201,
    );
    assert.equal((await changedMulti)[0].data, "changed/1");
    second.close();
    mailbox = original;
    ({ device, pub } = phone);
    const listen = await subscribe(true);
    assert.equal((await listen("https://other.test")).status, 403);
    const events = await listen();
    assert.equal(events.status, 101);
    assert.equal((await listen()).status, 403);
    const receiver = events.webSocket;
    const greeting = once(receiver, "message", {
      signal: AbortSignal.timeout(5000),
    });
    receiver.accept();
    assert.equal((await greeting)[0].data, "heartbeat-v1");
    const notification = once(receiver, "message", {
      signal: AbortSignal.timeout(5000),
    });
    ({ device, pub } = sender);
    assert.equal(
      (await call("deposit", owner, await signed("deposit", owner, { event })))
        .status,
      201,
    );
    assert.equal((await notification)[0].data, "changed");
    ({ device, pub } = phone);
    {
      const duplex = await (await subscribe(true, undefined, "mt-mail-v2"))();
      assert.equal(duplex.status, 101);
      assert.equal(duplex.headers.get("Sec-WebSocket-Protocol"), "mt-mail-v2");
      const live = duplex.webSocket;
      const receive = () =>
        once(live, "message", { signal: AbortSignal.timeout(5000) });
      const opened = receive();
      live.accept();
      assert.equal((await opened)[0].data, "heartbeat-v1");
      const request = async (id, action, proof) => {
        const reply = receive();
        live.send(
          JSON.stringify({
            id,
            action,
            body: { account: owner, device: pub, mailbox, ...proof },
          }),
        );
        const result = JSON.parse((await reply)[0].data);
        assert.equal(result.id, id);
        return result;
      };
      const pageProof = await signed("read", owner, { after: 0 });
      const page = await request(1, "read", pageProof);
      assert.equal(page.status, 200);
      assert.ok(page.value.items.length);
      assert.equal((await request(2, "read", pageProof)).status, 403);
      const duplicate = await request(
        3,
        "deposit",
        await signed("deposit", owner, { event }),
      );
      assert.equal(duplicate.status, 200);
      assert.equal(duplicate.value.id, event.slice(0, 64));
      assert.ok(
        await crypto.subtle.verify(
          "Ed25519",
          nodeKeys.publicKey,
          bytes(duplicate.value.signature, 64),
          text(
            [
              "mesh-talk-public-office-custody-v1",
              owner,
              mailbox,
              duplicate.value.id,
              duplicate.value.cursor,
              duplicate.value.expires,
            ].join("\n"),
          ),
        ),
      );
      // Exercise the foreground PWA path, including the pin and the nonce.
      const { attachOfficeSession } =
        await import("../../packages/web-protocol/office-request.js");
      const controller = new AbortController();
      const onReply = attachOfficeSession(
        remote,
        { account: owner, device: pub, mailbox, socketProof: 1 },
        live,
        controller.signal,
        () => controller.abort(),
      );
      const deliver = ({ data }) => onReply(data);
      live.addEventListener("message", deliver);
      globalThis.fetch = async () => assert.fail("an idle negotiated session needs no HTTPS preflight");
      try {
        const reader = { signing: device };
        const exchange = (action, packet) => mailRequest(
          { ...remote, signal: AbortSignal.timeout(4500) },
          reader, owner, mailbox, action, packet,
        );
        assert.equal((await exchange("directory", '{"revision":3,"data":"socket"}')).revision, 3);
        assert.deepEqual(await exchange("directory", '{"revision":0}'),
          { revision: 3, data: "socket" });
        const lease = await leasePacket(owner, Math.floor(Date.now()/1000)+10);
        assert.deepEqual(await exchange("presence", lease), {});
        const expired = await leasePacket(owner, now - 1);
        await assert.rejects(exchange("presence", expired), { status: 403 });
        const rows = await mailRequest(
          remote,
          reader,
          owner,
          mailbox,
          "read",
          0,
        );
        assert.ok(rows.items.length);
        const receipt = await mailRequest(
          remote,
          reader,
          owner,
          mailbox,
          "deposit",
          bytes(event, event.length / 2),
        );
        assert.equal(receipt.id, duplicate.value.id);
        live.removeEventListener("message", deliver);
        const discarded = receive();
        const pending = mailRequest(remote, reader, owner, mailbox, "read", 0);
        await discarded;
        controller.abort();
        await assert.rejects(pending, /Cannot verify HTTPS/);
      } finally {
        controller.abort();
        globalThis.fetch = originalFetch;
      }
      const denied = once(live, "close", { signal: AbortSignal.timeout(5000) });
      live.send(
        JSON.stringify({
          id: 4,
          action: "read",
          body: { account: owner, device: pub, mailbox: extra.mailbox },
        }),
      );
      assert.equal((await denied)[0].code, 1008);
      live.close();
    }
    ({ device, pub } = sender);
    const revokePhone = once(receiver, "close", {
      signal: AbortSignal.timeout(20000),
    });
    assert.equal(
      (await (await subscribe(false, undefined, "mt-wake-v1"))()).status,
      403,
    );
    const connect = await subscribe(false, undefined, "mt-mail-v2");
    const upgraded = await connect();
    assert.equal(upgraded.status, 101);
    const socket = upgraded.webSocket;
    const hello = once(socket, "message", {
      signal: AbortSignal.timeout(5000),
    });
    socket.accept();
    assert.equal((await hello)[0].data, "heartbeat-v1");
    const pong = once(socket, "message", { signal: AbortSignal.timeout(5000) });
    socket.send("ping");
    assert.equal((await pong)[0].data, "pong");
    assert.equal(upgraded.headers.get("Sec-WebSocket-Protocol"), "mt-mail-v2");
    const bridgeProof = await signed("read", owner, { after: 0 });
    const bridgeRead = async (id) => {
      const answer = once(socket, "message", {
        signal: AbortSignal.timeout(5000),
      });
      socket.send(
        JSON.stringify({
          id,
          action: "read",
          body: { account: owner, device: pub, mailbox, ...bridgeProof },
        }),
      );
      const reply = JSON.parse((await answer)[0].data);
      assert.equal(reply.id, id);
      return reply;
    };
    assert.ok((await bridgeRead(1)).value.items.length);
    assert.equal((await bridgeRead(2)).status, 403);
    const changed = once(socket, "message", {
      signal: AbortSignal.timeout(5000),
    });
    assert.equal((await connect()).status, 403);
    ({ device, pub } = phone);
    const valid = await announce(owner, now + 15);
    assert.equal((await call("presence", owner, valid)).status, 200);
    assert.equal((await call("presence", owner, valid)).status, 403);
    assert.equal((await changed)[0].data, "changed");
    const closed = once(socket, "close", {
      signal: AbortSignal.timeout(20000),
    });
    assert.equal(
      (await call("revoke", owner, { device: listener }, true)).status,
      200,
    );
    assert.equal((await closed)[0].code, 1008);
    assert.equal((await revokePhone)[0].code, 1008);
    receiver.close();
    socket.close();
    for (const invalid of [
      await announce(owner, now - 1),
      await announce(owner, now + 60),
      await announce(owner, now + 14, "00".repeat(64)),
    ])
      assert.equal((await call("presence", owner, invalid)).status, 403);
    assert.equal(
      (
        await call(
          "presence-bridge",
          owner,
          await signed("presence-bridge", owner, { packet: "{}" }),
        )
      ).status,
      403,
    );
    assert.equal(
      (await call("presence", roots[0], await announce(roots[0], now + 14)))
        .status,
      403,
    );
    const proof = await signed("deposit", roots[0], { event });
    const first = await call("deposit", roots[0], proof);
    assert.equal(first.status, 201);
    const receipt = await first.json();
    assert.equal(receipt.id, event.slice(0, 64));
    assert.equal((await call("deposit", roots[0], proof)).status, 403);
    await runtime.dispose();
    runtime = start();
    const again = await call(
      "deposit",
      roots[0],
      await signed("deposit", roots[0], { event }),
    );
    assert.deepEqual(await again.json(), receipt);
    const read = async (account) =>
      (
        await call("read", account, await signed("read", account, { after: 0 }))
      ).json();
    assert.deepEqual((await read(roots[0])).items, [
      { cursor: receipt.cursor, id: receipt.id, event },
    ]);
    assert.deepEqual((await read(roots[1])).items, []);
    const page = async (after) => {
      const proof = await signed("read", roots[0], { after });
      return (await call("read", roots[0], proof)).json();
    };
    const ids = [receipt.id];
    for (let i = 0; i < 9; i++) {
      const event = await makeEnvelope();
      const added = await call(
        "deposit",
        roots[0],
        await signed("deposit", roots[0], { event }),
      );
      assert.equal(added.status, 201);
      ids.push((await added.json()).id);
    }
    const batch = await page(0);
    assert.deepEqual(
      batch.items.map((x) => x.id),
      ids.slice(0, 8),
    );
    assert.equal(batch.more, true);
    const rest = await page(batch.items.at(-1).cursor);
    assert.deepEqual(
      rest.items.map((x) => x.id),
      ids.slice(8),
    );
    assert.equal(rest.more, false);
    {
      const readProof = await signed("read", roots[0], { after: 0 });
      assert.equal(
        (await call("read", roots[0], { ...readProof, after: 1 })).status,
        403,
      );
      assert.equal(
        (await call("read", roots[0], { ...readProof, batch: true })).status,
        400,
      );
    }
    const beforeLarge = rest.items.at(-1).cursor;
    for (let i = 0; i < 2; i++) {
      const event = await makeEnvelope(32768 + 28);
      assert.equal(
        (
          await call(
            "deposit",
            roots[0],
            await signed("deposit", roots[0], { event }),
          )
        ).status,
        201,
      );
    }
    const large = await page(beforeLarge);
    assert.equal(large.items.length, 1);
    assert.equal(large.more, true);
    assert.equal((await page(large.items[0].cursor)).more, false);
    const pending = await signed("read", roots[0], { after: 0 });
    assert.equal((await call("disable", roots[0], {}, true)).status, 200);
    assert.equal((await call("read", roots[0], pending)).status, 403);
    assert.equal(
      (
        await call(
          "deposit",
          roots[1],
          await signed("deposit", roots[1], { event }),
        )
      ).status,
      201,
    );
    const stale = await signed("read", roots[1], { after: 0 });
    assert.equal((await call("revoke", roots[1], {}, true)).status, 200);
    assert.equal((await call("read", roots[1], stale)).status, 403);

    const [rowAccount, byteAccount] = roots.slice(2);
    await runtime.dispose();
    runtime = start(undefined, true);
    const largeSize = 61440 + 28;
    const largeCount = Math.floor((4 * 1024 * 1024) / (largeSize + 212));
    await checkQuota(rowAccount, 540, 256);
    const filled = await checkQuota(byteAccount, largeSize, largeCount);
    // Restart a real full Worker with the default policy. The same
    // signed event previously refused now fits. The old one stays retired
    // through process replacement even when the operator disables eviction.
    await runtime.dispose();
    runtime = start();
    const replacement = await deposit(byteAccount, filled.rejected, 201);
    assert.ok(replacement.cursor > filled.lastReceipt.cursor);
    assert.deepEqual(await deposit(byteAccount, filled.rejected, 200), replacement);
    await runtime.dispose();
    runtime = start(undefined, true);
    assert.deepEqual(await deposit(byteAccount, filled.firstEvent, 410), {});
    assert.deepEqual(await deposit(byteAccount, await makeEnvelope(largeSize), 507), {});

    const nodeDir = await mkdtemp(pathJoin(dir, "quota-"));
    await writeFile(
      pathJoin(nodeDir, "settings.json"),
      JSON.stringify({
        ADMIN_TOKEN_HASH: hash,
        NODE_SIGNING_PKCS8: nodePkcs8,
        ACCOUNT_KEYS: [rowAccount, byteAccount].join(","),
        MAIL_OVERFLOW: "reject",
        PWA_ORIGIN: "https://example.org",
      }),
      { mode: 0o600 },
    );
    const worker = runtime;
    try {
      let byteQuota;
      await withNodeOffice(nodeDir, async (node) => {
        runtime = node;
        await checkQuota(rowAccount, 540, 256);
        byteQuota = await checkQuota(byteAccount, largeSize, largeCount);
        await assert.rejects(
          withNodeOffice(nodeDir, async () => {
            assert.fail("A second process opened the active office directory");
          }),
          /Node office exited before listening/,
        );
        const { WebSocket } = await import("ws");
        const receive = async (socket) =>
          String((await once(socket, "message", {
            signal: AbortSignal.timeout(5000),
          }))[0]);
        for (let attempt = 0; attempt < 2; attempt++) {
          const proof = {
            account: byteAccount,
            device: pub,
            mailbox,
            ...(await signed("presence-bridge", byteAccount, {
              packet: '{"subscribe":true}',
            })),
          };
          const socket = new WebSocket(node.socketOrigin + "/v1/wake", [
            "mt-mail-v2",
            Buffer.from(JSON.stringify(proof)).toString("base64url"),
          ]);
          try {
            assert.equal(await receive(socket), "heartbeat-v1");
            const pong = receive(socket);
            socket.send("ping");
            assert.equal(await pong, "pong");
            const body = {
              account: byteAccount,
              device: pub,
              mailbox,
              ...(await signed("read", byteAccount, { after: 0 })),
            };
            const reply = receive(socket);
            socket.send(JSON.stringify({ id: 1, action: "read", body }));
            const result = JSON.parse(await reply);
            assert.equal(result.id, 1);
            assert.equal(result.status, 200);
            assert.equal(result.value.items[0].id, byteQuota.firstReceipt.id);
          } finally {
            const closed = once(socket, "close", {
              signal: AbortSignal.timeout(5000),
            });
            socket.terminate();
            await closed;
          }
        }
        await node.stop("SIGKILL");
      });

      // Move one real stored envelope past its expiry while the only
      // writer is stopped. Reopen through the ordinary request path.
      const { DatabaseSync } = await import("node:sqlite");
      const database = new DatabaseSync(
        pathJoin(nodeDir, "host", byteAccount + ".sqlite"),
      );
      try {
        const { changes } = database
          .prepare("UPDATE mail SET expires=? WHERE id=?")
          .run(Date.now() - 1, byteQuota.firstReceipt.id);
        assert.equal(changes, 1);
      } finally {
        database.close();
      }
      await withNodeOffice(nodeDir, async (node) => {
        runtime = node;
        const read = await call(
          "read",
          byteAccount,
          await signed("read", byteAccount, { after: 0 }),
        );
        assert.equal(read.status, 200);
        const { items } = await read.json();
        assert.equal(items.length, 1);
        assert.ok(items[0].cursor > byteQuota.firstReceipt.cursor);
        const accepted = await deposit(
          byteAccount,
          byteQuota.rejected,
          201,
        );
        assert.ok(accepted.cursor > byteQuota.lastReceipt.cursor);
        assert.equal(accepted.id, byteQuota.rejected.slice(0, 64));
      });
    } finally {
      runtime = worker;
    }
  } finally {
    await runtime.dispose();
    await rm(dir, { recursive: true, force: true });
  }
});

test("Node office discards a saturated socket without queuing another frame", () => {
  const sent = [];
  const socket = {
    readyState: 1,
    bufferedAmount: 512 * 1024 - 13,
    send(message) {
      sent.push(message);
      this.bufferedAmount += Buffer.byteLength(message) + 10;
    },
    terminate() {
      this.readyState = 3;
    },
  };
  sendNodeOfficeFrame(socket, "邮");
  assert.equal(socket.bufferedAmount, 512 * 1024);
  sendNodeOfficeFrame(socket, "changed");
  sendNodeOfficeFrame(socket, "pong");
  assert.equal(socket.readyState, 3);
  assert.deepEqual(sent, ["邮"]);

  const healthy = { ...socket, readyState: 1, bufferedAmount: 0 };
  sendNodeOfficeFrame(healthy, "changed");
  assert.equal(healthy.readyState, 1);
  assert.deepEqual(sent, ["邮", "changed"]);
});

test("bridge wake hints reconcile and coalesce both directions", async () => {
  const socket = {};
  const received = [];
  const id = "4d544633" + "12".repeat(28);
  const done = watchSocket(
    socket,
    (box, kind) => received.push([box, bridgeWork(kind)]),
    () => {},
  );
  socket.onopen();
  for (const hint of ["mail", "presence", "local", "changed"]) {
    socket.onmessage({ data: hint + "/" + id });
  }
  socket.onmessage({ data: "mail/" + id + "0" });
  socket.onclose({ code: 1006 });
  await done;
  const all = bridgeWork("local") | bridgeWork("mail") | bridgeWork("presence");
  assert.deepEqual(received, [
    [undefined, all],
    [id, bridgeWork("mail")],
    [id, bridgeWork("presence")],
    [id, all],
  ]);
});

test("idle bridge detects silent proxy loss and never treats pong as mail", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const frames = [];
  let wakes = 0;
  const socket = {
    send: (value) => frames.push(value),
    close: () => frames.push("closed"),
  };
  const listen = () =>
    watchSocket(
      socket,
      () => wakes++,
      () => {},
    );
  const first = listen();
  socket.onopen();
  t.mock.timers.tick(60000);
  assert.deepEqual(frames, []);
  socket.onmessage({ data: "heartbeat-v1" });
  t.mock.timers.tick(25000);
  assert.deepEqual(frames, ["ping"]);
  socket.onmessage({ data: "pong" });
  assert.equal(wakes, 1);
  t.mock.timers.tick(24000);
  socket.onmessage({ data: "changed" });
  t.mock.timers.tick(2000);
  assert.equal(frames.length, 1);
  t.mock.timers.tick(23000);
  t.mock.timers.tick(10000);
  await assert.rejects(first, /timeout/);
  assert.deepEqual(frames, ["ping", "ping", "closed"]);
  const second = listen();
  socket.onopen();
  assert.equal(wakes, 3);
  socket.onmessage({ data: "heartbeat-v1" });
  socket.onclose({ code: 1008 });
  await assert.rejects(second, { status: 403 });
  t.mock.timers.tick(60000);
  assert.equal(frames.length, 3);
});

test("bridge shutdown retires the socket and rejects late wake hints", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const frames = [];
  const socket = {
    send: (value) => frames.push(value),
    close: () => frames.push("closed"),
  };
  const stop = new AbortController();
  let wakes = 0;
  const done = watchSocket(socket, () => wakes++, () => {}, undefined, stop.signal);
  socket.onopen();
  socket.onmessage({ data: "heartbeat-v1" });
  const lateMessage = socket.onmessage;
  stop.abort();
  await done;
  lateMessage({ data: "changed" });
  t.mock.timers.tick(60000);
  assert.equal(wakes, 1);
  assert.deepEqual(frames, ["closed"]);
});

for (const role of ["bridge", "account-bridge"]) {
  test(`phone promotion to ${role} retires only the affected live and mobile authority`, async (t) => {
    const storage = openOfficeStorage(":memory:");
    t.after(() => storage.close());
    const { sql } = storage;
    const account = "11".repeat(32), device = "22".repeat(32), peer = "33".repeat(32);
    const mailbox = "4d544633" + "44".repeat(28);
    const other = "4d544633" + "55".repeat(28);
    const scoped = role === "bridge";
    const sockets = [];
    function socket(...tags) {
      const client = {
        tags: ["device/" + device, ...tags],
        readyState: 1,
        close() { this.readyState = 2; },
      };
      sockets.push(client);
      return client;
    }
    const Account = accountClass(class {
      constructor(ctx) { this.ctx = ctx; }
    }, checks);
    const office = new Account({
      storage,
      getWebSockets: (tag) => sockets.filter((s) => s.tags.includes(tag)),
      getTags: (s) => s.tags,
    }, {});
    const promote = () => office.handle("grant", {
      account, role, device, ...(scoped ? { mailbox } : {}),
    });
    assert.equal((await office.handle("grant", { account, role: "account" }))[0], 200);
    const inventory = socket("inventory");
    const phone = socket("phone", "mail/" + mailbox);
    const otherPhone = socket("phone", "mail/" + other);
    const frame = { visit: "66".repeat(32), expires: Date.now() + 20000 };
    const offer = (target, box) => office.forwardLive(target, {
      account, device, mailbox: box,
      packet: JSON.stringify({ ...frame, peer, listen: "offer" }),
    })[0];
    const answer = (box) => office.forwardLive({ readyState: 1 }, {
      account, device: peer, mailbox: box,
      packet: JSON.stringify({ ...frame, peer: device, listen: "answer" }),
    })[0];
    assert.equal(offer(phone, mailbox), 200);
    assert.equal(offer(otherPhone, other), 200);
    const alert = (key, box) => sql.exec(
      "INSERT INTO alerts VALUES(?,?,?,?,1,0,?)", key, box, "{}", "ab".repeat(16), crypto.randomUUID(),
    );
    const ceremony = (key, box) => sql.exec(
      "INSERT INTO ceremony VALUES(?,?,?,?,?)", key, box, "register", crypto.randomUUID(), Date.now() + 60000,
    );
    alert(device, mailbox);
    alert(device, other);
    alert(peer, mailbox);
    ceremony(device, mailbox);
    ceremony(peer, mailbox);
    const has = (table, key, box) => sql.exec(
      "SELECT 1 FROM " + table + " WHERE device=? AND mailbox=?", key, box,
    ).toArray().length === 1;
    const capabilities = async (box) => {
      const [status, result] = await office.handle("challenge", { account, device, mailbox: box });
      assert.equal(status, 200);
      return [result.live, result.accountAccess];
    };
    // An existing device grant must not override a subsequent bridge grant.
    for (const box of [mailbox, other]) {
      sql.exec("INSERT INTO grants VALUES(?,?)", device, box);
      assert.deepEqual(await capabilities(box), [1, true]);
    }
    assert.equal((await promote())[0], 200);
    assert.deepEqual({
      capability: await capabilities(mailbox),
      invitation: answer(mailbox),
      permit: office.live.has(phone),
      alert: has("alerts", device, mailbox),
      ceremony: has("ceremony", device, mailbox),
    }, { capability: [0, false], invitation: 409, permit: false, alert: false, ceremony: false });
    // Replaying an existing grant also repairs rows retained by an older host.
    alert(device, mailbox);
    ceremony(device, scoped ? other : mailbox);
    assert.equal((await promote())[0], 200);
    assert.equal(has("alerts", device, mailbox), false);
    assert.equal(has("alerts", device, other), scoped);
    assert.equal(has("ceremony", device, scoped ? other : mailbox), scoped);
    assert.equal(has("alerts", peer, mailbox), true);
    assert.equal(has("ceremony", peer, mailbox), true);
    assert.equal(inventory.readyState, 1);
    assert.equal(answer(other), scoped ? 200 : 409);
    assert.deepEqual(await capabilities(other), scoped ? [1, true] : [0, false]);
  });
}

test("bridge notifications coalesce, encrypt, retry, expire and revoke", async (t) => {
  const { DatabaseSync } = await import("node:sqlite");
  const { setup, enqueue, enqueueInbox, mobile, drain, clear } = await import("./mobile.mjs");
  const db = new DatabaseSync(":memory:");
  t.after(() => db.close());
  const sql = {
    exec(q, ...params) {
      if (!params.length && q.includes(";")) return db.exec(q);
      const rows = db.prepare(q).all(...params);
      return { toArray: () => rows };
    },
  };
  setup(sql);
  db.exec(
    "CREATE TABLE settings(disabled INTEGER);CREATE TABLE bridges(device TEXT,mailbox TEXT);INSERT INTO bridges VALUES('bridge','box')",
  );
  const ctx = {
    storage: {
      sql,
      getAlarm: async () => null,
      setAlarm: async () => {},
      transactionSync: (fn) => fn(),
    },
  };
  const pair = async () => {
    const keys = await crypto.subtle.generateKey(
      { name: "ECDSA", namedCurve: "P-256" },
      true,
      ["sign", "verify"],
    );
    return {
      publicKey: Buffer.from(
        await crypto.subtle.exportKey("raw", keys.publicKey),
      ).toString("base64url"),
      privateKey: (await crypto.subtle.exportKey("jwk", keys.privateKey)).d,
    };
  };
  const vapid = await pair();
  const env = {
    PWA_ORIGIN: "https://example.org",
    VAPID_PRIVATE_KEY: vapid.privateKey,
    VAPID_PUBLIC_KEY: vapid.publicKey,
    VAPID_SUBJECT: "https://example.org",
  };
  const b = { device: "phone", mailbox: "box" };
  const p = {
    op: "subscribe",
    token: "ab".repeat(16),
    subscription: {
      endpoint: "https://localhost/test",
      keys: {
        auth: Buffer.alloc(16).toString("base64url"),
        p256dh: (await pair()).publicKey,
      },
    },
  };
  const request = (op, extra = {}) => mobile(ctx, env, b, { op, ...extra }, () => true, checks);
  assert.equal((await request("unsubscribe", { response: {} }))[0], 403);
  assert.equal((await request("test", { response: {} }))[0], 403);
  assert.equal((await request("remove"))[0], 409);
  const second = "https://second.example.org";
  const both = { ...env, PWA_ORIGIN: env.PWA_ORIGIN + "," + second };
  const from = (origin, data) => mobile(ctx, both, b, data, () => true, checks, origin);
  assert.equal((await from(null, { op: "register" }))[0], 403);
  assert.equal((await from(second, { op: "register" }))[0], 200);
  const answer = { op: "register", response: {} };
  assert.equal((await from(env.PWA_ORIGIN, answer))[0], 403);
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM ceremony").get().n, 1);
  assert.equal((await from(second, answer))[0], 403);
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM ceremony").get().n, 0);
  db.prepare("INSERT INTO passkey VALUES(?,?)").run(b.device, JSON.stringify({ id: "other", origin: second }));
  assert.equal((await from(env.PWA_ORIGIN, { op: "status" }))[0], 403);
  assert.equal((await from(second, { op: "status" }))[1].id, "other");
  db.exec("DELETE FROM passkey");
  const [, initial] = await request("register");
  assert.ok(initial.challenge);
  const fill = db.prepare("INSERT INTO ceremony VALUES(?,?,?,?,?)");
  for (let i = 1; i < 256; ++i)
    fill.run("other-" + i, "box", "register", "pending", Date.now() + 120000);
  const [replacementStatus, replaced] = await request("register");
  assert.equal(replacementStatus, 200);
  assert.notEqual(replaced.challenge, initial.challenge);
  assert.equal((await mobile(ctx, env, { ...b, device: "new" }, { op: "register" }, () => true, checks))[0], 429);
  assert.equal(db.prepare("SELECT COUNT(*) AS n FROM ceremony").get().n, 256);
  db.exec("DELETE FROM ceremony");
  const call = () => mobile(ctx, env, b, p, () => true, checks);
  assert.equal((await call())[0], 400);
  p.subscription.endpoint = "https://web.push.apple.com/fake#";
  assert.equal((await call())[0], 400);
  p.subscription.endpoint = "https://web.push.apple.com/fake";
  const validPoint = p.subscription.keys.p256dh;
  p.subscription.keys.p256dh = Buffer.from([4, ...new Uint8Array(64)]).toString("base64url");
  assert.equal((await call())[0], 400);
  p.subscription.keys.p256dh = validPoint;
  assert.equal((await mobile(ctx, env, b, p, () => false, checks))[0], 403);
  assert.equal((await call())[0], 200);
  const unavailable = await mobile(ctx, { PWA_ORIGIN: env.PWA_ORIGIN }, b, { op: "status" }, () => true, checks);
  assert.equal(unavailable[1].enabled, false);
  const get = () => db.prepare("SELECT * FROM alerts").get();
  const expected = structuredClone(p.subscription);
  // Opting in is separate from legacy per-chat consent. A signed account
  // phone can replace exactly its own group, with one compare-and-set.
  const anchor = {device: "other-phone", mailbox: "4d544633" + "aa".repeat(28)};
  const target = "4d544633" + "bb".repeat(28);
  const update = {...p, inbox: 1, previous: null, targets: [[target, "cd".repeat(16)]]};
  const group = (data, verified = true, origin = env.PWA_ORIGIN, limits = checks) =>
    mobile(ctx, both, anchor, {inbox: 1, ...data}, () => true, limits, origin, () => verified);
  assert.equal((await group(update, false))[0], 403);
  assert.equal((await group({...update, targets: [...update.targets, ...update.targets]}))[0], 400);
  assert.equal((await group({...update, targets: Array(97).fill(update.targets[0])}))[0], 400);
  assert.equal((await group(update, true, undefined, {...checks, mobileRecordLimit: 2}))[0], 507);
  assert.equal((await group(update))[0], 200);
  assert.equal((await group(update))[0], 409);
  assert.equal((await group({op:"status"}, true, second))[0], 403);
  assert.deepEqual((await group({op:"status"}))[1].inbox,
    {version:1, revision:update.token, count:1, legacy:false});
  const arrived = () => db.prepare("SELECT due FROM alerts WHERE device=? AND mailbox=?")
    .get(anchor.device, target)?.due;
  enqueueInbox(sql, {device:"sender", mailbox:"box"}, "phone");
  assert.equal(get().due, null);
  enqueueInbox(sql, {device:"sender", mailbox:target}, "different-phone");
  enqueueInbox(sql, {device:anchor.device, mailbox:target});
  assert.equal(arrived(), null);
  enqueueInbox(sql, {device:"sender", mailbox:target}, anchor.device);
  const initialDue = arrived();
  assert.ok(initialDue > Date.now());
  enqueueInbox(sql, {device:"bridge", mailbox:target});
  assert.equal(arrived(), initialDue);
  const renew = {...update, previous:update.token, token:"ee".repeat(16)};
  assert.equal((await group(renew))[0], 200);
  assert.equal(arrived(), initialDue);
  const mute = {...renew, previous:renew.token, token:"ff".repeat(16), targets:[]};
  assert.equal((await group(mute))[0], 200);
  enqueueInbox(sql, {device:"bridge", mailbox:target});
  assert.equal(arrived(), undefined);
  assert.equal((await group({op:"unsubscribe",previous:renew.token}))[0], 409);
  assert.equal((await group({op:"unsubscribe",previous:mute.token}))[0], 200);
  assert.equal(db.prepare("SELECT COUNT(*) n FROM alerts").get().n, 1);
  p.subscription.extra = "x".repeat(9000);
  p.subscription.keys.extra = "unused";
  assert.equal((await call())[0], 200);
  assert.deepEqual(JSON.parse(get().subscription), { ...expected, origin: env.PWA_ORIGIN });
  for (const op of ["status", "unsubscribe", "test", "register"]) {
    assert.equal((await from(second, { op }))[0], 403);
  }
  assert.equal((await from(second, p))[0], 403);
  assert.equal((await from(env.PWA_ORIGIN, { op: "status" }))[1].enabled, true);
  db.prepare("INSERT INTO passkey VALUES(?,?)").run(b.device, '{"id":"credential"}');
  assert.equal((await request("status"))[0], 403);
  assert.equal((await from(env.PWA_ORIGIN, { op: "status" }))[0], 403);
  db.prepare("UPDATE passkey SET credential=? WHERE device=?").run(
    JSON.stringify({ id: "credential", origin: env.PWA_ORIGIN }), b.device,
  );
  assert.ok((await call())[1].challenge);
  const bound = () => db.prepare("SELECT op FROM ceremony WHERE device=?").get(b.device)?.op;
  const { endpoint, keys } = expected;
  assert.deepEqual(JSON.parse(bound()), [env.PWA_ORIGIN, JSON.stringify([p.op, p.token, endpoint, keys.auth, keys.p256dh])]);
  const proof = { ...p, response: {} };
  assert.equal((await request("subscribe", { ...proof, token: "cd".repeat(16) }))[0], 403);
  assert.ok(bound());
  // Extra fields do not bind the assertion. A matching but invalid proof consumes it.
  assert.equal((await request("subscribe", { ...proof, subscription: expected }))[0], 403);
  assert.equal(bound(), undefined);
  db.exec("DELETE FROM passkey");
  enqueue(sql, b);
  assert.equal(get().due, null);
  const bridge = { ...b, device: "bridge" };
  enqueue(sql, bridge);
  const due = get().due;
  enqueue(sql, bridge);
  assert.equal(get().due, due);
  let status = 503;
  const send = t.mock.method(
    globalThis,
    "fetch",
    async () => new Response(null, { status }),
  );
  const run = async () => {
    db.exec("UPDATE alerts SET due=0");
    await drain(ctx, env, checks);
  };
  await run();
  assert.equal(send.mock.callCount(), 1);
  const { body, headers, redirect } = send.mock.calls[0].arguments[1];
  assert.equal(body.byteLength, 4096);
  assert.equal(redirect, "manual");
  assert.match(headers.authorization, /^vapid /);
  assert.equal(get().attempts, 1);
  status = 307;
  await run();
  assert.ok(get().due > Date.now());
  status = 201;
  await run();
  assert.equal(get().due, null);
  status = 410;
  await run();
  assert.equal(get(), undefined);
  const beforeRevocation = send.mock.callCount();
  assert.equal(beforeRevocation, 4);
  await call();
  enqueue(sql, bridge);
  clear(sql, "phone");
  await run();
  assert.equal(send.mock.callCount(), beforeRevocation);

  await call();
  assert.equal((await mobile(ctx, env, b, { op: "test" }, () => true, checks))[0], 200);
  assert.equal(get().attempts, -1);
  status = 503;
  for (const delay of [5000, 10000, 20000, 40000, 0]) {
    const before = Date.now();
    await run();
    if (delay) {
      assert.ok(get().due >= before + delay);
      assert.ok(get().due <= Date.now() + delay);
    } else assert.equal(get().due, null);
  }
  assert.equal(get().attempts, 5);
  const sent = send.mock.callCount();
  db.prepare("UPDATE alerts SET subscription=?").run(JSON.stringify(expected));
  assert.equal((await request("status"))[0], 403);
  assert.equal((await from(env.PWA_ORIGIN, { op: "unsubscribe" }))[0], 403);
  await run();
  assert.equal(send.mock.callCount(), sent);
  assert.equal(get(), undefined);
});

test("phone message details keep receipt clocks separate and skip missing times", async () => {
  const { describeTimes } = await import("../../pwa/src/chat-tools.ts");
  const en = (label) => label;
  const sent = describeTimes({ clock: 1000, confirmedAt: 62000, receiptAt: 65000 }, en);
  assert.match(sent, /Recipient device confirmed/);
  assert.match(sent, /Receipt delay/);
  assert.doesNotMatch(sent, /Received on this device/);
  const skew = describeTimes({ clock: 3000, receivedAt: 1000 }, en);
  assert.match(skew, /Device clocks may differ/);
  assert.doesNotMatch(skew, /≈/);
  assert.equal(describeTimes({ clock: 0, receiptAt: Number.MAX_VALUE }, en), "");
});

test("phone presence renewal survives equivalent directories but not grant changes", async () => {
  const { presencePermissions, OnlineObservations } = await import("../../pwa/src/office.ts");
  const grant = { generation: "1", tag: "tag", through: 10, proof: "a" };
  const contacts = [{ account: "a", availability: grant }, { account: "b" }];
  const captured = presencePermissions(new Map(), contacts);
  assert.equal(presencePermissions(captured, [
    { account: "b", name: "Updated" },
    { account: "a", availability: { ...grant } },
  ]), captured);
  for (const change of [{ generation: "2" }, { through: 11 }, { tag: "x" }, { proof: "b" }])
    assert.notEqual(presencePermissions(captured, [
      { account: "a", availability: { ...grant, ...change } }, contacts[1],
    ]), captured);
  assert.notEqual(presencePermissions(captured, [contacts[0]]), captured);
  assert.notEqual(presencePermissions(captured, [contacts[0], { account: "c" }]), captured);

  const live = new OnlineObservations();
  for (let i = 0; i < 65; i++) live.observe(String(i), 10000, false, 0);
  live.observe("0", 15000, false, 5000);
  live.observe("1", 10000, false, 5000); // A replay must not refresh eviction order.
  live.observe("65", 15000, false, 5000);
  assert.equal(live.get("0", 6000).until, 15000);
  assert.equal(live.get("1", 6000), undefined);
  assert.equal(live.get("0", 15000), undefined);
});

test("routed online presentation tolerates gaps without extending proof or replay", async () => {
  const { OnlineObservations } = await import("../../pwa/src/office.ts");
  const peers = new OnlineObservations();
  // The same original publication can have just 500 ms left on arrival.
  peers.observe("routed", 15000, true, 14500);
  peers.observe("private", 15000, false, 14500);
  assert.equal(peers.nextChange(14500), 15000);
  assert.deepEqual(peers.get("routed", 14999), { until: 15000, slow: false });
  assert.equal(peers.get("private", 15000), undefined);
  assert.deepEqual(peers.get("routed", 15000), { until: 120000, slow: true });
  peers.observe("routed", 15000, true, 22000);
  assert.equal(peers.nextChange(22000), 120000);
  peers.observe("routed", 31000, false, 23000);
  assert.equal(peers.get("routed", 24000).slow, false);
  assert.equal(peers.nextChange(31000), 120000);
  assert.equal(peers.get("routed", 120000), undefined);
  peers.observe("routed", 23500, true, 21000);
  peers.forgetMissing(new Map());
  assert.equal(peers.get("routed", 22000), undefined);
  peers.observe("routed", 26000, true, 24000);
  peers.clear();
  assert.equal(peers.nextChange(24000), Infinity);
});

test("foreground leases publish promptly and ignore stale or retired replies", async () => {
  const { leaseDelay, observeOfficeLeases } = await import("../../pwa/src/office.ts");
  const slow = Promise.withResolvers();
  const retired = Promise.withResolvers();
  const seen = [];
  let active = true;
  const now = Date.now();
  const turn = observeOfficeLeases(
    [
      Promise.resolve(now - 1),
      Promise.reject(Error("unreachable")),
      Promise.resolve(now + 12000),
      slow.promise,
      retired.promise,
    ],
    () => {
      if (!active) throw Error("switched contact");
    },
    (until) => seen.push(until),
  );
  await Promise.resolve();
  assert.deepEqual(seen, [now + 12000]);
  slow.resolve(now + 10000);
  await Promise.resolve();
  active = false;
  retired.resolve(now + 15000);
  await turn;
  assert.deepEqual(seen, [now + 12000]);
  assert.equal(leaseDelay(0), 7000);
  assert.equal(leaseDelay(5000), 2000);
  assert.equal(leaseDelay(16000), 1000);
});

test("foreground nodes reuse sockets, bound subscriptions and retire stale callbacks", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const sockets = [],
    changes = [];
  class Socket {
    readyState = 1;
    send(frame) {
      assert.equal(frame, "ping");
    }
    constructor(url, [protocol]) {
      this.url = url;
      this.protocol = protocol;
      sockets.push(this);
    }
    close() {
      this.closed = true;
    }
    receive(data) {
      this.onmessage({ data });
    }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const pool = officeListener(
    (office, event, box) => changes.push([office.key, event, box]),
    () => {},
  );
  t.after(() => pool.reset());
  const routes = Array.from({ length: 8 }, (_, i) => ({
    office: { key: String(i) },
    url: "https://office" + i + ".test",
    scope: "owner/a/b",
    mailbox: "a",
    proof: async () => ({ mailbox: "a", also: [{ mailbox: "b" }] }),
  }));
  pool.sync(routes);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sockets.length, 4);
  assert.ok(sockets.every((socket) => socket.protocol === "mt-mail-v2"));
  for (const socket of sockets) socket.receive("heartbeat-v1");
  assert.equal(changes.length, 8);
  pool.sync(routes.map((route) => ({ ...route, mailbox: "b" })));
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sockets.length, 4);
  sockets[0].receive("changed/1");
  assert.deepEqual(changes.at(-1), ["0", "changed/1", "b"]);
  pool.result(routes[0].office, false);
  assert.equal(
    pool.rank(routes.slice(0, 2).map((row) => row.office))[0].key,
    "1",
  );
  pool.retryRead(routes[0].office, "b");
  pool.retryRead(routes[0].office, "b");
  pool.retryRead(routes[0].office, "unknown");
  t.mock.timers.tick(30000);
  for (const socket of sockets) socket.receive("pong");
  assert.equal(changes.length, 10);
  assert.deepEqual(changes.at(-1), ["0", "retry", "b"]);
  const stale = sockets[0].onmessage;
  sockets[0].onclose();
  t.mock.timers.tick(1600);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sockets.length, 5);
  assert.ok(sockets[0].closed);
  assert.ok(sockets.slice(1).every((s) => !s.closed));
  sockets[4].receive("heartbeat-v1");
  assert.deepEqual(changes.slice(-2), [
    ["4", "ready", "a"],
    ["4", "ready", "b"],
  ]);
  pool.sync(routes);
  assert.ok(pool.ready(routes[4].office));
  assert.ok(!pool.ready(routes[0].office));
  pool.reset();
  stale({ data: "changed" });
  assert.equal(changes.length, 12);
  assert.ok(sockets.every((s) => s.closed));
  // Two session owners can overlap during replacement. The losing owner
  // must not start a reconnect loop that displaces the winning one.
  const replacement = officeListener(() => {}, () => {});
  t.after(() => replacement.reset());
  pool.sync([routes[0]]);
  await new Promise((resolve) => setImmediate(resolve));
  const retiring = sockets.at(-1);
  retiring.receive("heartbeat-v1");
  replacement.sync([routes[0]]);
  await new Promise((resolve) => setImmediate(resolve));
  const active = sockets.at(-1);
  active.receive("heartbeat-v1");
  assert.ok(retiring.closed);
  const count = sockets.length;
  t.mock.timers.tick(1600);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sockets.length, count);
  assert.equal(pool.ready(routes[0].office), false);
  assert.equal(replacement.ready(routes[0].office), true);
  replacement.reset();
  let finish;
  pool.sync([
    { ...routes[0], proof: () => new Promise((resolve) => (finish = resolve)) },
  ]);
  pool.reset();
  finish({ mailbox: "a" });
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(sockets.length, count);
});

test("foreground heartbeats require the negotiated protocol and an outstanding ping", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let now = 0;
  t.mock.method(performance, "now", () => now);
  let socket;
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.protocol = protocol;
      socket = this;
    }
    close() {
      this.readyState = 3;
    }
    send(frame) {
      assert.equal(frame, "ping");
    }
    receive(data) {
      this.onmessage({ data });
    }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const changes = [];
  let resetOnReady = false;
  const pool = officeListener(
    (_, hint) => changes.push(hint),
    (_, ready) => {
      if (ready && resetOnReady) pool.reset();
    },
  );
  t.after(() => pool.reset());
  async function start() {
    pool.reset();
    pool.sync([{ url: "https://gateway.test", scope: "owner", proof: async () => ({}) }]);
    await new Promise((resolve) => setImmediate(resolve));
  }
  await start();
  now += 10000;
  socket.receive("heartbeat-v1");
  assert.equal(socket.readyState, 3);
  await start();
  socket.protocol = "";
  socket.receive("heartbeat-v1");
  assert.equal(socket.readyState, 3);
  assert.deepEqual(changes, []);
  await start();
  socket.receive("heartbeat-v1");
  t.mock.timers.tick(30000);
  socket.receive("pong");
  assert.ok(pool.ready());
  socket.receive("pong");
  assert.equal(socket.readyState, 3);
  await start();
  socket.receive("heartbeat-v1");
  t.mock.timers.tick(30000);
  now += 10000;
  socket.receive("pong");
  assert.equal(socket.readyState, 3);
  await start();
  resetOnReady = true;
  socket.receive("heartbeat-v1");
  assert.equal(socket.readyState, 3);
  assert.deepEqual(changes, ["ready", "ready"]);
});

test("foreground path loss wakes a sleeping office without waiting for another online event", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const sockets = [];
  t.mock.property(globalThis, "WebSocket", class {
    constructor(url, [protocol]) {
      this.protocol = protocol;
      this.host = url.hostname;
      sockets.push(this);
    }
    close() { this.closed = true; }
  });
  const pool = officeListener(() => {}, () => {});
  t.after(() => pool.reset());
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const local = { desktopId: "home", scope: "owner", url: "https://home.local",
    proof: async () => ({ nonce: [] }) };
  const remote = { office: { key: "remote" }, scope: "owner", url: "https://remote.test",
    mailbox: "a", proof: async () => ({ mailbox: "a" }) };
  const lan = { ...remote, office: { key: "lan" }, url: "https://lan.local" };
  const attempts = () => sockets.filter(s => s.host === "remote.test");
  pool.sync([local, lan, remote]);
  await settle();
  const [desktop, office] = ["home.local", "lan.local"].map(host =>
    sockets.find(s => s.host === host));
  for (const s of [desktop, office]) s.onmessage({ data: "heartbeat-v1" });
  for (const delay of [1500, 2500, 4500]) {
    attempts().at(-1).onclose();
    t.mock.timers.tick(delay);
    now += delay;
    await settle();
  }
  assert.equal(attempts().length, 4);
  attempts().at(-1).onclose();
  desktop.onclose();
  await settle();
  assert.equal(attempts().length, 4, "one working path remains");
  office.onclose();
  await settle();
  assert.equal(attempts().length, 5, "retry immediately on the last live path loss");
  pool.networkChanged();
  await settle();
  assert.equal(attempts().length, 5, "do not overlap handshakes");
  attempts().at(-1).onmessage({ data: "heartbeat-v1" });
  pool.networkChanged();
  t.mock.timers.tick(9000);
  await settle();
  assert.ok(pool.ready(remote.office));
  assert.equal(attempts().length, 5, "cancel the old backoff timer");
});

test("desktop freshness is bound to the subscription and expires across directory changes", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const desktopId = Buffer.from(await crypto.subtle.exportKey("raw", signing.publicKey)).toString("hex");
  const nonce = crypto.getRandomValues(new Uint8Array(32));
  const frame = async (seconds, value = nonce) => {
    const body = "mesh-talk-phone-fresh-v1\n" + Buffer.from(value).toString("hex") + "\n" + seconds;
    const signature = await crypto.subtle.sign("Ed25519", signing.privateKey, Buffer.from(body));
    return "fresh/" + seconds + "/" + Buffer.from(signature).toString("hex");
  };
  let socket;
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      socket = this;
      this.protocol = protocol;
      assert.equal(url.search, "?fresh=1");
    }
    close() { this.closed = true; }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const events = [], renewals = [];
  const applied = Promise.withResolvers();
  const pool = officeListener((_, event) => events.push(event), () => {}, (token, until) => {
    renewals.push([token, until]);
    applied.resolve();
  });
  t.after(() => pool.reset());
  pool.sync([{ desktopId, scope: "account", url: "https://mac.local", proof: async () => ({ nonce: [...nonce] }) }]);
  await new Promise(resolve => setImmediate(resolve));
  const receive = data => socket.onmessage({ data });
  receive("heartbeat-v1");
  const original = pool.projection();
  assert.ok(original);
  const expires = Math.floor(Date.now() / 1000) + 9;
  const live = await frame(expires);
  receive(live);
  await applied.promise;
  assert.deepEqual(renewals, [[original, expires * 1000]]);
  const verify = crypto.subtle.verify.bind(crypto.subtle);
  let gate = Promise.withResolvers();
  t.mock.method(crypto.subtle, "verify", async (...args) => {
    const valid = await verify(...args);
    gate.resolve();
    return valid;
  });
  receive(await frame(expires - 20));
  await gate.promise;
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(renewals.length, 1, "an expired pulse cannot renew the projection");
  gate = Promise.withResolvers();
  // A real directory event wins while the verification is outstanding.
  receive(live);
  receive("directory");
  assert.notEqual(pool.projection(), original);
  await gate.promise;
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(renewals.length, 1);
  assert.deepEqual(events, ["ready", "directory"]);
  receive(await frame(expires, new Uint8Array(32)));
  for (let n = 0; !socket.closed && n < 100; n++)
    await new Promise(resolve => setTimeout(resolve, 2));
  assert.ok(socket.closed);
  assert.equal(renewals.length, 1);
  assert.equal(pool.projection(), undefined);
});

test("foreground desktops compete by latency without evicting LAN and public mailbox sockets", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const sockets = [];
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.protocol = protocol;
      this.url = url;
      sockets.push(this);
    }
    close() { this.closed = true; }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const pool = officeListener(() => {}, () => {});
  t.after(() => pool.reset());
  const computers = ["home", "near", "similar", "spare", "extra"].map(desktopId => ({
    desktopId, scope: "account", url: "https://" + desktopId + ".local",
    proof: async () => ({nonce: []}),
  }));
  const mail = ["lan1.local","lan2.local","public1.example","public2.example"].map(key => ({
    office: { key }, scope:"account", url:"https://" + key,
    mailbox:"a", proof:async () => ({mailbox:"a"}),
  }));
  pool.sync([...computers,...mail]);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(sockets.length, 8);
  sockets.sort((a,b)=>Number(a.protocol === "mt-mail-v2")-Number(b.protocol === "mt-mail-v2"));
  assert.ok(sockets.slice(0,4).every(s => s.protocol === "mt-wake-v1"));
  assert.ok(sockets.slice(4).every(s => s.protocol === "mt-mail-v2"));
  // The faster handshake arrives first. A close runner-up should not oscillate.
  now = 15;
  sockets[1].onmessage({data:"heartbeat-v1"});
  now = 40;
  sockets[2].onmessage({data:"heartbeat-v1"});
  now = 300;
  sockets[0].onmessage({data:"heartbeat-v1"});
  for (const s of sockets.slice(4)) s.onmessage({data:"heartbeat-v1"});
  assert.equal(pool.desktopId(), "near");
  pool.result(undefined,false);
  assert.equal(pool.desktopId(), "similar");
  sockets[2].onclose();
  assert.equal(pool.desktopId(), "home");
  assert.ok(pool.ready(undefined));
  t.mock.timers.tick(1600);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(sockets.length, 9);
  assert.equal(sockets[8].url.hostname,"extra.local");
  pool.sync([...computers,...mail]);
  assert.ok(!sockets[8].closed);
  pool.sync(mail);
  assert.equal(pool.desktopId(), undefined);
  assert.ok(mail.every(m => pool.ready(m.office)));
  assert.ok(sockets.slice(0,4).every(s => s.closed));
  assert.ok(sockets.slice(4,8).every(s => !s.closed));
});

test("office aliases change only after verification and retire pending probes", async () => {
  const { officeEndpoints } = await import("../../pwa/src/office.ts");
  const lan = "https://office.local:8878", remote = "https://office.workers.dev";
  const local = {key:"k",url:lan}, outside = {...local,url:remote};
  const choices = new Map([["k", {lan,remote}]]);
  const probes = [], changes = [];
  const routes = officeEndpoints(o => new Promise(resolve => probes.push({o,resolve})), k=>changes.push(k));
  routes.configure(choices);
  assert.equal(routes.resolve(outside).url,lan);
  const turn = routes.probe(local,true);
  await routes.probe(local,true);
  assert.equal(probes.length,1);
  assert.equal(routes.resolve(local).url,lan);
  assert.equal(probes[0].o.url,remote);
  probes[0].resolve(true);
  await turn;
  assert.equal(routes.resolve(local).url,remote);
  assert.equal(routes.resolve({...local,key:"other"}).url,lan);
  routes.reset();
  const home = routes.probe(outside);
  assert.equal(probes[1].o.url,lan);
  probes[1].resolve(true);
  await home;
  assert.equal(routes.resolve(outside).url,lan);
  routes.reset();
  const late = routes.probe(local,true);
  routes.configure(new Map());
  assert(probes[2].o.signal.aborted);
  probes[2].resolve(true);
  await late;
  assert.deepEqual(changes,["k","k"]);
  assert.equal(routes.resolve(local).url,lan);
});

test("office proxy fixes its upstream and omits credentials and management paths", async () => {
  const {default: edge}=await import("./proxy-worker.mjs");
  const sent=[];
  const env={MINI:{async fetch(url,opts){sent.push({url,opts}); return new Response("ok");}}};
  const send=(path,method="POST")=>edge.fetch(new Request("https://edge.example/v1/"+path,
    {method,headers:{Cookie:"secret",Authorization:"secret",Origin:"https://pwa.example"}}),env);
  for(const p of ["grant","deny","apply","presence-bridge","read?host=other","federate"])
    assert.equal((await send(p)).status,404);
  const landing=await edge.fetch(new Request("https://edge.example/"),env);
  assert.match(await landing.text(),/verify the office key/);
  assert.equal((await send("events","GET")).status,404);
  assert.equal(sent.length,0);
  const response=await send("read");
  assert.equal(response.headers.get("Cache-Control"),"no-store");
  assert.equal(sent[0].url,"http://localhost/v1/read");
  assert.equal(sent[0].opts.redirect,"manual");
  assert.equal(sent[0].opts.headers.get("origin"),"https://pwa.example");
  assert.equal(sent[0].opts.headers.get("cookie"),null);
  assert.equal(sent[0].opts.headers.get("authorization"),null);
});

test("foreground public offices fail over on socket loss and recover without reapproval", async t => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const sockets = [];
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.url = url;
      this.protocol = protocol;
      sockets.push(this);
    }
    close() { this.readyState = 3; }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const pool = officeListener(() => {}, () => {});
  t.after(() => pool.reset());
  const routes = ["first", "second"].map(key => ({
    office: { key, url: "https://" + key + ".example" },
    url: "https://" + key + ".example",
    scope: "owner", mailbox: "a", proof: async () => ({ mailbox: "a" }),
  }));
  const offices = routes.map(r => r.office);
  pool.sync(routes, offices[0]);
  await new Promise(resolve => setImmediate(resolve));
  for (const socket of sockets) socket.onmessage({ data: "heartbeat-v1" });
  pool.routeHint(offices[0], "a", true, Date.now() + 10000);
  assert.equal(pool.rank(offices)[0], offices[0]);
  const first = sockets.find(s => s.url.hostname === "first.example");
  const late = first.onmessage;
  first.onclose();
  late({ data: "heartbeat-v1" });
  assert.equal(pool.ready(offices[0]), false);
  assert.equal(pool.rank(offices)[0], offices[1]);
  assert.equal(pool.better(offices[1], offices[0]), true);
  t.mock.timers.tick(1600);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(sockets.length, 3);
  sockets[2].onmessage({ data: "heartbeat-v1" });
  assert.equal(pool.ready(offices[0]), true);
  assert.equal(pool.ready(offices[1]), true);
  pool.routeHint(offices[1], "a", true);
  assert.equal(pool.rank(offices)[0], offices[1]);
});

test("office sampling reaches late approvals without dropping the sender or waking disabled routes", async t => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  // Keep heartbeat deadlines separate from unrelated HTTP timers. A
  // stale cancellation must not clear the first connection's ping.
  const timers = new Map();
  let tick = 0;
  t.mock.method(globalThis, "setTimeout", (run, delay) => {
    const handle = {};
    timers.set(handle, { run, due: tick + delay });
    return handle;
  });
  t.mock.method(globalThis, "clearTimeout", handle => timers.delete(handle));
  function advance(ms) {
    const end = tick + ms;
    for (;;) {
      const next = [...timers].sort((a,b) => a[1].due - b[1].due)[0];
      if (!next || next[1].due > end) break;
      timers.delete(next[0]);
      tick = next[1].due;
      next[1].run();
    }
    tick = end;
  }
  let now = 0;
  t.mock.method(performance, "now", () => now);
  const sockets = [];
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.url = url;
      this.protocol = protocol;
      sockets.push(this);
    }
    send(frame) { assert.equal(frame, "ping"); }
    close() { this.closed = true; }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const seen = new Set();
  const pool = officeListener((office, event) => {
    if (event === "ready") seen.add(office.key);
  }, () => {});
  t.after(() => pool.reset());
  const routes = Array.from({length: 26}, (_, i) => ({
    office: {key: String(i), url: "https://office" + i + ".example"}, scope: "owner", mailbox: "a",
    url: "https://office" + i + ".example", proof: async () => ({mailbox:"a"}),
  }));
  const flush = () => new Promise(resolve => setImmediate(resolve));
  pool.sync(routes, routes[0].office);
  pool.disconnectOffice("17");
  const current = () => sockets.filter(s => !s.closed);
  for (let pass = 0; pass < 26; pass++) {
    await flush();
    assert.equal(current().length, 4);
    for (const socket of current()) {
      if (socket.opened) continue;
      socket.opened = true;
      socket.onmessage({data:"heartbeat-v1"});
    }
    now += 30000;
    advance(30000);
    for (const socket of current().sort((a,b) => Number(b.url.hostname === "office24.example") - Number(a.url.hostname === "office24.example"))) {
      now += socket.url.hostname === "office24.example" ? 1 : 100;
      socket.onmessage({data:"pong"});
    }
    await flush();
    assert.ok(pool.ready(routes[0].office), JSON.stringify({pass, seen:seen.size,hosts:current().map(s=>s.url.hostname)}));
  }
  assert.equal(seen.size, 25);
  assert.ok(!seen.has("17"));
  const choices = routes.map(r => r.office);
  assert.equal(pool.rank(choices)[0].key, "24");
  const fast = choices[24], relay = choices[0];
  pool.routeHint(fast, "a", false);
  pool.routeHint(relay, "a", true);
  assert.equal(pool.rank(choices)[0], relay);
  assert.equal(pool.better(relay, fast), true);
  pool.routeHint(fast, "other", undefined, undefined, 10000);
  pool.routeHint(fast, "a", undefined, undefined, 15001);
  assert.equal(pool.rank(choices)[0], relay);
  pool.routeHint(fast, "a", undefined, undefined, 5000);
  assert.equal(pool.rank(choices)[0], fast);
  assert.equal(pool.rank(choices,false)[0], relay);
  assert.equal(pool.better(fast,relay), true);
  now += 5001;
  assert.equal(pool.rank(choices)[0], relay);
  pool.routeHint(fast, "a", undefined, undefined, 10000);
  pool.routeHint(fast, "", false, undefined, 0);
  assert.equal(pool.rank(choices)[0], relay);
  pool.routeHint(relay, "a", true, undefined, -10000);
  assert.equal(pool.rank(choices)[0], relay);
  pool.routeHint(relay, "a", true, undefined, 10000);
  pool.routeHint(fast, "other", undefined, Date.now() + 10000);
  assert.equal(pool.rank(choices)[0], relay);
  pool.routeHint(fast, "a", undefined, Date.now() + 10000);
  assert.equal(pool.rank(choices)[0], fast);
  assert.equal(pool.rank(choices, false)[0], relay);
  assert.equal(pool.better(fast, relay), true);
  const wall = Date.now();
  t.mock.method(Date, "now", () => wall + 16000);
  now += 16000;
  assert.equal(pool.rank(choices)[0], fast);
  // Fast heartbeats alone should not win over slow custody receipts.
  pool.result(choices[24], true, undefined, 3000);
  assert.notEqual(pool.rank(choices)[0].key, "24");
  for (let i = 0; i < 10; i++) pool.result(choices[24], true, undefined, 1);
  assert.equal(pool.rank(choices)[0].key, "24");
  pool.reset();
  assert.equal(timers.size, 0);
  advance(120000);
  assert.equal(current().length, 0);
});

test("HTTPS-only suggestions yield slots, preferred offices can join, and reset retires queued routes", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const sockets = [];
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.protocol = protocol;
      this.url = url;
      sockets.push(this);
    }
    close() { this.closed = true; }
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const pool = officeListener(() => {}, () => {});
  t.after(() => pool.reset());
  let checks = 0;
  const routes = Array.from({ length: 17 }, (_, i) => ({
    office: { key: "office" + i },
    url: "https://office" + i + ".example",
    scope: "account/chat", mailbox: "chat",
    proof: async () => {
      if (i === 0) { checks++; return; }
      return {mailbox: "chat"};
    },
  }));
  const flush = () => new Promise(resolve => setImmediate(resolve));
  pool.sync(routes);
  await flush();
  assert.equal(sockets.length, 4);
  for (const socket of sockets) socket.onmessage({data:"heartbeat-v1"});
  assert.ok(pool.ready(routes[4].office));
  assert.ok(!pool.ready(routes[15].office));
  pool.sync(routes, routes[15].office);
  await flush();
  assert.equal(checks, 1);
  assert.equal(pool.nextHttpStandby(undefined), routes[0].office);
  assert.equal(pool.nextHttpStandby(undefined), undefined);
  assert.equal(sockets.length, 5);
  assert.equal(sockets.filter(s => !s.closed).length, 4);
  assert.equal(sockets.at(-1).url.hostname, "office15.example");
  sockets.at(-1).onclose();
  t.mock.timers.tick(1600);
  await flush();
  assert.equal(sockets.length, 6);
  assert.equal(sockets.at(-1).url.hostname, "office4.example");
  assert.ok(!sockets.some(s => s.url.hostname === "office16.example"));
  pool.sync(routes, routes[15].office);
  assert.ok(!sockets.at(-1).closed);
  sockets.at(-1).onclose();
  pool.reset();
  t.mock.timers.tick(65000);
  await flush();
  assert.equal(sockets.length, 6);
  assert.ok(sockets.every(s => s.closed));
});

test("challenge pressure defers metadata for one device without suppressing receipt traffic", async t => {
  const { mailProof } = await import("../../packages/web-protocol/office-request.js");
  const signing = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const key = hex(new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)));
  const office = { url:"https://admission.test", key };
  let clock = 1, requests = 0;
  t.mock.method(performance,"now", () => clock);
  t.mock.method(globalThis, "fetch", async (url, init) => {
    requests++;
    if (url.pathname === "/v1/challenge")
      return new Response(null, {status:429,headers:{"Retry-After":"3"}});
    assert.equal(url.pathname, "/v1/identity");
    const sig = await crypto.subtle.sign("Ed25519", signing.privateKey,
      text("mesh-talk-public-office-identity-v1\n" + JSON.parse(init.body).client));
    return Response.json({signature:hex(new Uint8Array(sig)), accountAccess:true});
  });
  const request = (action, signer = signing) => assert.rejects(
    mailProof(office, {signing:signer}, key, key, action, "{}"), { status:429 });
  await request("directory");
  await request("presence");
  assert.equal(requests, 2);
  await request("directory", await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]));
  await request("deposit");
  assert.equal(requests, 6);
  clock += 3001;
  await request("directory");
  assert.equal(requests, 8);
});

test("account subscriptions ignore the roster and native watches require explicit frame support", async (t) => {
  const { mailProof } = await import("../../packages/web-protocol/office-request.js");
  const { federatedMailbox, federatedMailboxId } = await import("../../packages/web-protocol/mailbox.js");
  const keys = async () => ({
    signing: await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]),
    exchange: await crypto.subtle.generateKey("X25519", false, ["deriveBits"]),
  });
  const phone = { ...await keys(), certificate: { signature: new Uint8Array(64) } };
  const other = await keys();
  const raw = async (pair) => new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  const peer = {public:{ ed25519_pub:await raw(other.signing), x25519_pub:await raw(other.exchange) }};
  const id = await federatedMailboxId(phone, peer);
  assert.deepEqual(id, (await federatedMailbox(phone, peer)).id);
  const ids = Array.from({length: 128}, (_, i) => "4d544633" + i.toString(16).padStart(56, "0"));
  const inbox = t.mock.fn(async () => ids);
  const key = hex(await raw(other.signing));
  let challenge;
  t.mock.method(globalThis, "fetch", async (url, init) => {
    if (url.pathname === "/v1/challenge")
      return Response.json({events:1, nonce:"aa".repeat(32), accountAccess:true, ...challenge});
    assert.equal(url.pathname, "/v1/identity");
    const signature = await crypto.subtle.sign("Ed25519", other.signing.privateKey,
      text("mesh-talk-public-office-identity-v1\n" + JSON.parse(init.body).client));
    return Response.json({signature:hex(new Uint8Array(signature)), accountAccess:true});
  });
  const proof = (capabilities) => {
    challenge = capabilities;
    return mailProof({url:"https://office.test", key, inbox}, phone, key, hex(id), "events", '{"subscribe":true}');
  };
  assert.equal((await proof({inbox:1})).packet, '{"subscribe":true,"inbox":1}');
  assert.equal((await proof({inbox:2,accountAccess:false})).packet, '{"subscribe":true}');
  assert.equal(await proof({events:0}), undefined);
  assert.equal(inbox.mock.callCount(), 0);
  for (const inboxFrame of [undefined, false, "false"]) {
    const legacy = await proof({inbox:2, inboxFrame});
    assert.match(legacy.packet, /^inbox-v1\//);
    assert.equal(Buffer.from(legacy.packet.slice(9), "base64url").length, 63 * 28);
    assert.deepEqual([...legacy.watched], ids.slice(0, 63));
    assert.ok(!JSON.stringify(legacy).includes("watched"));
  }
  const modern = await proof({inbox:2,inboxFrame:true});
  assert.equal(modern.watchFrame.length, 128 * 28);
  assert.deepEqual([...modern.watched], ids);
  assert.match(modern.packet, /^inbox-v2\//);
});

test("changing the visible conversation reuses account inboxes without granting mailbox operations", async t => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  const boxes = Array.from({ length: 21 }, (_, i) => "4d544633" + (i + 1).toString(16).padStart(56, "0"));
  const sockets = [];
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.protocol = protocol;
      sockets.push(this);
    }
    close() { this.readyState = 3; }
    send() {}
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const changes = [];
  const pool = officeListener((_, ...event) => changes.push(event), () => {});
  t.after(() => pool.reset());
  let greet = false;
  const sync = async (box, revision = 1, owner = "phone") => {
    pool.sync(['{"subscribe":true,"inbox":1,"push":1}', "inbox-v1/", '{"subscribe":true}'].map((packet,i) => ({
      office: { key: String(i) }, url: "https://office" + i + ".test",
      scope: owner, recent: box, watchRevision: revision, mailbox: box,
      proof: async (_, live) => {
        live(true);
        return { mailbox: box, packet, watched: i === 1 ? new Set(boxes) : undefined };
      },
    })));
    await new Promise(resolve => setImmediate(resolve));
    if (!greet) return;
    for (const s of sockets) if (!s.greeted && s.readyState === 1) {
      s.greeted = true;
      s.onmessage({data:"heartbeat-v1"});
    }
  };
  await sync(boxes[0]);
  await sync(boxes[1]);
  assert.equal(sockets.length, 3, "a slow handshake belongs to the device");
  greet = true;
  await sync(boxes[1]);
  await sync(boxes[1]);
  assert.equal(sockets.length, 4, "only the obsolete legacy proof needs replacement");
  const offices = [0,1].map(i => ({key:String(i),url:"https://office"+i+".test"}));
  const [first,second] = offices;
  pool.routeHint(first, boxes[1], true);
  pool.routeHint(second, boxes[1], false, undefined, 15000);
  assert.equal(pool.rank(offices)[0],second);
  await sync(boxes[2]);
  pool.routeHint(second, boxes[1], undefined, undefined, 15000);
  assert.equal(pool.rank(offices)[0],first,"a late hint must not follow the reused socket");
  for (const box of boxes.slice(2)) await sync(box);
  assert.equal(sockets.length, 3 + 20, "only the legacy scope reconnects");
  assert.deepEqual(sockets.slice(0, 3).map(s => s.readyState), [1,1,3]);
  assert.equal(pool.callSession({key:"1",url:"https://office1.test"},boxes[1]), undefined);
  sockets[0].onmessage({data:"changed"});
  sockets[1].onmessage({data:"inbox/" + boxes[1] + "/8"});
  assert.deepEqual(changes.at(-2), ["changed", boxes[0]]);
  assert.deepEqual(changes.at(-1), ["inbox", boxes[1], 8]);
  await sync("4d544633" + "ff".repeat(28));
  assert.equal(sockets[1].readyState, 3, "unwatched native target needs new proof");
  assert.equal(sockets[0].readyState, 1);
  sockets[0].onerror();
  const pending = sockets.length;
  for (const box of boxes.slice(0, 4)) await sync(box);
  assert.equal(sockets.length, pending + 4, "office backoff survives navigation");
  await sync(boxes[1], 2, "other-device");
  assert.equal(sockets.length, pending + 4 + 3, "a new device never inherits a retry");
});

test("only native watch sets reconnect on a directory membership change", async (t) => {
  const { officeListener } = await import("../../pwa/src/office.ts");
  const sockets = [];
  class Socket {
    readyState = 1;
    constructor(url, [protocol]) {
      this.protocol = protocol;
      sockets.push(this);
    }
    close() { this.readyState = 3; }
    send() {}
  }
  t.mock.property(globalThis, "WebSocket", Socket);
  const pool = officeListener(() => {}, () => {});
  t.after(() => pool.reset());
  const sync = async (revision, owner = "a") => {
    pool.sync(['{"subscribe":true,"inbox":1}', "inbox-v1/", '{"subscribe":true}'].map((packet, i) => ({
      office: { key: String(i) },
      url: "https://office" + i + ".test",
      scope: owner,
      mailbox: "box",
      watchRevision: revision,
      proof: async () => ({mailbox: "box", packet}),
    })));
    await new Promise((resolve) => setImmediate(resolve));
  };
  await sync(1);
  for (const socket of sockets) socket.onmessage({data:"heartbeat-v1"});
  await sync(1);
  assert.equal(sockets.length, 3);
  await sync(2);
  assert.deepEqual(sockets.map(s => s.readyState), [1,3,1,1]);
  await sync(2, "replacement");
  assert.deepEqual(sockets.map(s => s.readyState), [3,3,3,3,1,1,1]);
});

test("directory coverage requires a current pinned responder even for an empty answer", () => {
  const directory = new DirectoryInterests({});
  const end = Math.floor(Date.now() / 1000) + 15;
  const input = {
    lease: ["test", "owner", "device", "1", end, "session", 1, end].join("\n"),
    grants: [["interest", "dps", "proof"]],
    signature: "signed",
  };
  const sources = new Map();
  const sent = [];
  const read = () => directory.request(input, sources,
    (_, frame) => sent.push(frame.split("/")[1]));
  assert.deepEqual(read(), { coverage: "disconnected" });
  sources.set("source", {});
  assert.deepEqual(read(), { coverage: "pending" });
  assert.equal(directory.accept("other", sent[0], []), false);
  assert.deepEqual(read(), { coverage: "pending" });
  assert.equal(directory.accept("source", sent[0], []), true);
  assert.equal(directory.accept("source", sent[0], []), false);
  assert.deepEqual(read(), { coverage: "answered", peers: [] });
  assert.equal(sent.length, 1);
  sources.clear();
  assert.deepEqual(read(), { coverage: "disconnected" });
  sources.set("other", {});
  assert.deepEqual(read(), { coverage: "pending" });
  directory.clear();
  assert.equal(directory.accept("source", sent[0], []), false);
});

test("participant turns query only accounts missing fresh public evidence and fence late replies", async (t) => {
  const now = 1_900_000_000;
  t.mock.method(Date, "now", () => now * 1000);
  const owner = "ff".repeat(32),
    device = "ef".repeat(32);
  const members = Array.from({ length: 5 }, (_, i) =>
    (i + 1).toString().padStart(2, "0").repeat(32),
  );
  const calls = [];
  const env = {
    ACCOUNT_KEYS: [owner, ...members].join(","),
    MAIL: {
      getByName: (id) => ({
        readAvailability: (account, viewer) => {
          assert.equal(viewer, owner);
          assert.equal(account, id);
          calls.push(id);
          return { signature: id };
        },
      }),
    },
  };
  const office = new Availability({
    participantReference: (_, key) => key,
    reference: (_, key) => key,
    lease: () => true,
    participant: () => true,
    grant: () => true,
  });
  let sequence = 0;
  const renew = (federated, options) => {
    calls.length = 0;
    const data = {
      lease: ["test", owner, device, 1, now + 120, "session", ++sequence, now + 15].join("\n"),
      signature: "signature",
      grants: members.slice(0, 4).map((key) => [key, "dps", "proof"]),
      availability: 2,
      preferAnnouncements: true,
      ...options,
    };
    return office.exchange(env, { account: owner, device }, data, () => true, federated);
  };
  const announcement = (key, ttl = 12) => ({
    announce: { account_cert: { account_ed25519_pub: [...bytes(key, 32)] } },
    expires_at_secs: now + ttl,
  });
  const full = async () => ({
    coverage: "federated",
    peers: members.slice(0, 4).map((key) => announcement(key)),
  });
  const [status, result] = await renew(full);
  assert.equal(status, 200);
  assert.equal(result.peers.length, 4);
  assert.deepEqual(result.proofs, []);
  assert.deepEqual(calls, []);
  await renew(async () => ({
    coverage: "federated",
    peers: [
      announcement(members[0]),
      announcement(members[1], 7),
      announcement(members[2], 0),
      announcement(members[3], 16),
      announcement(members[4]),
    ],
  }));
  assert.deepEqual(calls.sort(), members.slice(1, 4));
  for (const carrier of [
    async () => ({ coverage: "syncing" }),
    async () => {
      throw Error("offline");
    },
  ]) {
    const [code, page] = await renew(carrier);
    assert.equal(code, 200);
    assert.equal(page.proofs.length, 4);
    assert.deepEqual(calls.sort(), members.slice(0, 4));
  }
  await renew(full, { preferAnnouncements: undefined });
  assert.equal(calls.length, 4);
  await renew(full, { availability: 1 });
  assert.equal(calls.length, 4);
  const delayed = Promise.withResolvers();
  const pending = renew(() => delayed.promise);
  office.revoke(device);
  delayed.resolve({ coverage: "unavailable" });
  assert.deepEqual(await pending, [403, {}]);
  assert.deepEqual(calls, []);
});

test("public announcements merge by device, expire at origin and survive loss of one source", (t) => {
  const now = 1900000000;
  t.mock.method(Date, "now", () => now * 1000);
  // The signed native fixture exercises the real WASM verifier. Isolate the
  // carrier policy, audience, cursor and lifetime here using synthetic keys.
  const office = new PublicAnnouncements({
    announcement: (_, name) => name === "public",
    participantReference: (owner, account) => owner + account.slice(0, 2),
  });
  const pins = new Set(["west", "east"]);
  const peer = (id, lifetime = 12, owner = 1) => ({
    expires_at_secs: now + lifetime,
    announce: {
      name: "public", user_id: id.toString(16).padStart(32, "0"),
      post_office: false, tcp_port: 443, sig: Array(64).fill(0),
      ed25519_pub: Array(32).fill(id), x25519_pub: Array(32).fill(2),
      account_cert: {
        device_ed25519_pub: Array(32).fill(id),
        account_ed25519_pub: Array(32).fill(owner), signature: Array(64).fill(0),
      },
    },
  });
  const send = (source, peers, after = "") => office.exchange(source, pins, {peers, after});
  const read = () => office.read({lease:"test\nowner\nphone\n1\n2000000000",
    grants:[["owner01","dps"]]}, pins);
  const viewer = {lease:"test\nowner\nphone\n1\n2000000000\nsession\n1\n"+(now+15),
    grants:[["owner01","dps","proof"]]};
  const subscribe = version => office.subscribe(viewer,{id:"stream",version,expires:now+15},read());
  assert.deepEqual(subscribe(0),{id:"stream",version:1,reset:true,peers:[],fresh:[]});
  send("east",[peer(2,9,2)]);
  assert.deepEqual(office.changes(pins),[]);
  send("east",[peer(1,9)]);
  const [update] = office.changes(pins);
  assert.deepEqual(update.page,{id:"stream",version:2,reset:false,peers:[peer(1,9)],fresh:[]});
  send("east",[peer(1,13)]);
  assert.deepEqual(office.changes(pins),[]);
  assert.deepEqual(subscribe(2),{id:"stream",version:3,reset:false,peers:[],
    fresh:[[peer(1).announce.user_id,now+13]]});
  // Lose the version 3 response. Recovery must return a complete current
  // snapshot, including the signed bytes that a compact update omits.
  assert.deepEqual(subscribe(2),{id:"stream",version:1,reset:true,peers:[peer(1,13)],fresh:[]});
  office.withdraw("owner","phone");
  send("west",[peer(3,14)]);
  assert.deepEqual(office.changes(pins),[]);
  office.clear();
  subscribe(0);
  Date.now.mock.mockImplementation(() => (now+16)*1000);
  send("east",[peer(1,20)]);
  assert.deepEqual(office.changes(pins),[]);
  office.clear();
  Date.now.mock.mockImplementation(() => now*1000);
  const bad = peer(2);
  bad.announce.name = "tampered";
  assert.equal(send("untrusted", [peer(1)]), undefined);
  assert.equal(send("east", [peer(1), bad]), undefined);
  assert.equal(send("east", [peer(1,16)]), undefined);
  assert.deepEqual(read(), []);
  const extra = peer(1,9);
  extra.announce.remark = "private";
  assert.ok(send("east", [extra,peer(2,8),peer(3,12,2)]).changed);
  assert.deepEqual(read(), [peer(1,9)]);
  assert.ok(send("west", [peer(1,13)]).changed);
  assert.equal(send("west", [peer(1,11)]).changed, false);
  assert.deepEqual(read(), [peer(1,13)]);
  office.revoke("west");
  assert.deepEqual(read(), [peer(1,9)]);
  pins.delete("east");
  assert.deepEqual(read(), []);
  pins.add("east");
  Date.now.mock.mockImplementation(() => (now+9)*1000);
  assert.deepEqual(read(), []);
  office.clear();
  Date.now.mock.mockImplementation(() => now*1000);
  const page = Array.from({length:32},(_,i)=>peer(i+1));
  assert.equal(send("east", [...page, peer(33)]), undefined);
  send("east", page);
  send("east", [peer(33)]);
  const first = send("west", []).value;
  assert.deepEqual(first.peers,page);
  assert.deepEqual(send("west", [], first.next).value.peers,[peer(33)]);
  assert.equal(send("east", []).value.peers.length,0);
  office.clear();
  assert.deepEqual(read(), []);
});

test("compact federation accepts exact binary limits and rejects ambiguous frames", async () => {
  const {decodePeerFrame} = await import("./office-peers.mjs");
  const frame = (header, data) => Buffer.concat([Buffer.from(header+"\n"),data]);
  const max = Buffer.alloc(65024, 10);
  assert.equal(decodePeerFrame(frame("{}".padEnd(1024),max)).event,max.toString("hex"));
  assert.throws(() => decodePeerFrame(frame("{}".padEnd(1025),max)));
  assert.throws(() => decodePeerFrame(frame("{}",Buffer.alloc(65025))));
  assert.throws(() => decodePeerFrame(frame("{}",Buffer.alloc(0))));
  assert.throws(() => decodePeerFrame(frame('{"event":"1234"}',max)));
  assert.throws(() => decodePeerFrame(frame("[]",max)));
  assert.throws(() => decodePeerFrame(Buffer.from("{}")));
});

test("transit resolves both admission lists once without admitting relay principals or exceeding eight accounts", () => {
  const keys = Array.from({length: 10}, (_, n) => n.toString(16).repeat(64));
  const id = "4d544e31" + "10".repeat(28);
  const config = {
    ACCOUNT_KEYS: keys.slice(0, 2).join(","),
    DIRECT_ACCOUNTS: keys.slice(1, 8).join(","),
    TRANSIT_NETWORK: [id, keys[9]].join(","),
  };
  assert.deepEqual(transitNetwork(config).accounts, keys.slice(0, 8));
  const extra = DIRECT_ACCOUNTS => transitNetwork({...config, DIRECT_ACCOUNTS}).accounts;
  // Neither a malformed extension nor one that cannot fit may displace a legacy owner.
  for (const entries of [keys.slice(1, 9), [keys[4], keys[9]], [keys[4], id], [keys[4], keys[4]]])
    assert.deepEqual(extra(entries.join(",")), keys.slice(0, 2));
  assert.deepEqual(transitNetwork({...config, ACCOUNT_KEYS: ""}).accounts, keys.slice(1, 8));
});

test("federated custody survives restart and fences prior policy and membership", async (t) => {
  const dir = await mkdtemp(pathJoin(tmpdir(), "mesh-transit-"));
  const scope = "4d544e31" + "10".repeat(28);
  const mailbox = "4d544633" + "11".repeat(28);
  const control = "4d544633" + "00".repeat(28);
  const secret = "Bearer " + crypto.randomUUID();
  const generate = async () => {
    const keys = await crypto.subtle.generateKey("Ed25519", true, [
      "sign",
      "verify",
    ]);
    const device = hex(
      new Uint8Array(await crypto.subtle.exportKey("raw", keys.publicKey)),
    );
    const sign = async (input) =>
      hex(
        new Uint8Array(
          await crypto.subtle.sign("Ed25519", keys.privateKey, input),
        ),
      );
    return { device, sign, keys };
  };
  const [root, phone, relay, other] = await Promise.all(
    Array.from({ length: 4 }, generate),
  );
  const account = root.device;
  const certificate = await root.sign(
    join(
      text("mesh-talk-device-cert-v1"),
      bytes(account, 32),
      bytes(phone.device, 32),
    ),
  );
  const sibling = await generate();
  sibling.certificate = await root.sign(
    join(text("mesh-talk-device-cert-v1"),bytes(account,32),bytes(sibling.device,32)),
  );
  phone.certificate = certificate;
  const recipientRoot = await generate();
  const recipient = await generate();
  recipient.account = recipientRoot.device;
  recipient.certificate = await recipientRoot.sign(
    join(text("mesh-talk-device-cert-v1"), bytes(recipient.account, 32), bytes(recipient.device, 32)),
  );
  const source = await officeModules();
  // Intercept the provider only after workerd has built and dispatched the
  // encrypted request. A Node fetch mock cannot verify Worker request options.
  const vapid = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"],
  );
  const pushKey = Buffer.from(await crypto.subtle.exportKey("raw", vapid.publicKey)).toString("base64url");
  const endpoint = "https://web.push.apple.com/fixture";
  const pushes = [];
  source.outboundService = async (req) => {
    pushes.push({
      url: req.url,
      method: req.method,
      signed: req.headers.get("authorization")?.startsWith("vapid "),
      encoding: req.headers.get("content-encoding"),
      bytes: (await req.arrayBuffer()).byteLength,
    });
    // Accept the first alert so a retry cannot stand in for the second.
    // A redirect must not pass the subscription request to another origin.
    if (pushes.length === 2)
      return new Response(null, { status: 307, headers: { Location: "https://redirect.invalid/push" } });
    return new Response(null, { status: 201 });
  };
  const bindings = {
    PWA_ORIGIN: "https://phone.test",
    VAPID_SUBJECT: "https://phone.test",
    VAPID_PUBLIC_KEY: pushKey,
    VAPID_PRIVATE_KEY: (await crypto.subtle.exportKey("jwk", vapid.privateKey)).d,
    // The phone is admitted only for direct delivery. The recipient is on
    // both lists. Exercise the same asymmetric topology across restarts.
    ACCOUNT_KEYS: recipient.account,
    DIRECT_ACCOUNTS: [account, recipient.account].join(","),
    ADMIN_TOKEN_HASH: hex(await digest(text(secret))),
    NODE_SIGNING_PKCS8: hex(
      new Uint8Array(
        await crypto.subtle.exportKey("pkcs8", root.keys.privateKey),
      ),
    ),
  };
  const start = (member) =>
    startOfficeRuntime({
      source,
      resourcePersistencePath: dir,
      bindings: {
        ...bindings,
        TRANSIT_NETWORK: [scope, member.device].join(","),
      },
    });
  let worker = start(relay);
  const post = async (action, body, status = 200) => {
    const reply = await worker.dispatchFetch(
      "https://office.test/v1/" + action,
      {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          ...(["grant", "revoke"].includes(action)
            ? { Authorization: secret }
            : {}),
        },
        body: JSON.stringify(body),
      },
    );
    const value = await reply.json();
    assert.equal(reply.status, status, action);
    return value;
  };
  const context = (sender, box) =>
    sender.certificate
      ? { account: sender.account ?? account, device: sender.device, certificate: sender.certificate, mailbox: box }
      : { account: sender.account ?? scope, device: sender.device, mailbox: box };
  const request = async (sender, action, value, expected = 200, age = {}, dispatch = post) => {
    const anchor = "4d544633" + "22".repeat(28);
    const b = context(sender, action === "presence-bridge" ? control : action === "mobile" ? anchor : mailbox);
    const { nonce } = await dispatch("challenge", b);
    let payload =
      action === "read"
        ? (age.lifetime ? "page-v2:" : "page-v1:") + (age.after ?? 0)
        : hex(
            await digest(
              action === "deposit" ? value : text(JSON.stringify(value)),
            ),
          );
    if (age.to) payload = "direct-v1:" + age.to + ":" + payload;
    if (age.expires) payload = "until-v1:" + age.expires + ":" + payload;
    const signature = await sender.sign(
      text(
        await officeRequestText(
          action,
          b.account,
          b.device,
          b.mailbox,
          nonce,
          payload,
        ),
      ),
    );
    return dispatch(
      action,
      {
        ...b,
        ...age,
        nonce,
        signature,
        ...(action === "read"
          ? { after: age.after ?? 0 }
          : action === "deposit"
            ? { event: hex(value) }
            : { packet: JSON.stringify(value) }),
      },
      expected,
    );
  };
  const inventory = (sender) =>
    request(sender, "presence-bridge", { discover: true });
  const consent = (enabled, revision) =>
    request(phone, "directory", {
      transit: 1,
      enabled,
      revision,
      network: scope,
    });
  const envelope = async (sender = phone, quiet = false) => {
    const body = crypto.getRandomValues(new Uint8Array(540));
    const fields = new Uint8Array(108 + body.length);
    fields.set(bytes(mailbox, 32));
    fields.set(bytes(sender.device, 32), 32);
    fields.set(body.subarray(0, 8), 64);
    if (quiet) fields.set(text("MTQ1"), 80);
    new DataView(fields.buffer).setBigUint64(100, BigInt(body.length), true);
    fields.set(body, 108);
    const domain = text("mesh-talk-event-v1");
    const id = await digest(join(domain, fields));
    return join(
      id,
      fields,
      Uint8Array.of(64, 0, 0, 0, 0, 0, 0, 0),
      bytes(await sender.sign(join(domain, id)), 64),
    );
  };
  try {
    await post("grant", { account, role: "account" });
    await post("grant", { account: scope, role: "account" }, 403);
    await request(relay, "directory", { transit: 1 }, 403);
    // Different admitted accounts share an office with no bridge or LAN.
    await post("grant", { account: recipient.account, role: "account" });
    const address = async (id, device) =>
      hex(await digest(join(text("mesh-talk-account-v1"), bytes(id, 32)))).slice(0, 32) + device;
    const to = await address(recipient.account, recipient.device);
    await t.test("public peers forward only authorized new mail and recover a lost signed receipt", async t => {
      const Account = accountClass(class {
        constructor(ctx) { this.ctx = ctx; }
      }, checks);
      const keys = await Promise.all([generate(), generate()]);
      const stores = [openOfficeStorage(":memory:"), openOfficeStorage(":memory:")];
      t.after(() => stores.forEach(store => store.close()));
      const envs = await Promise.all(keys.map(async (k,i) => ({
        ...bindings,
        NODE_SIGNING_PKCS8: hex(new Uint8Array(await crypto.subtle.exportKey("pkcs8",k.keys.privateKey))),
        OFFICE_FEDERATION: JSON.stringify({self:k.device,peers:[{url:"https://office"+(1-i)+".test",key:keys[1-i].device}]}),
        TRANSIT_NETWORK: [scope,relay.device].join(","),
      })));
      const clients = [phone,recipient];
      const owners = stores.map((storage,i) =>
        new Account({storage,getWebSockets:()=>[]},envs[i]));
      const dispatch = i => async (action,body,expected=200) => {
        const [code,result] = await owners[i].handle(action,body);
        assert.equal(code,expected,action);
        return result;
      };
      const enable = (i,enabled,revision=0) => request(clients[i],"directory",
        {transit:1,network:scope,enabled,revision},200,{},dispatch(i));
      for (const i of [0,1]) {
        const own = clients[i].account ?? account;
        envs[i].MAIL = {getByName: name => name===own ? owners[i] :
          {transitChanged:async()=>{},handle:async()=>[403,{}]}};
        await dispatch(i)("grant",{account:own,role:"account"});
      }
      let captured, lose = true, calls = 0, redirect = true, wrongOffice = true;
      let challenges = 0, compact = 0, legacy = false;
      const hint = async (device = phone) => {
        const lease = JSON.stringify({account,device:device.device,mailbox,expires:Math.floor(Date.now()/1000)+14});
        const signature = await device.sign(text("mesh-talk-office-presence-v1\n"+lease));
        return (await request(device,"presence",{lease,signature},200,{},dispatch(0))).peerRouteMs;
      };
      const relayRequest = (body,headers={}) => office.fetch(new Request("https://office1.test/v1/federate",
        {method:"POST",body:JSON.stringify(body),headers}),envs[1],checks);
      t.mock.method(globalThis,"fetch",async (url,init) => {
        assert.equal(init.redirect,"manual");
        if (redirect) return Response.redirect("https://untrusted.test/",307);
        if (wrongOffice && url.endsWith("/identity"))
          return office.fetch(new Request(url,init),envs[0],checks);
        if (url.endsWith("/identity")) {
          challenges++;
          // The same retained cursor can acquire an earlier deadline while
          // the first peer identity check is in flight.
          if (challenges === 1) {
            const expires = Date.now() + 120000;
            const replay = await request({...other,account},"deposit",wire,200,{expires},dispatch(0));
            assert.equal(replay.expires,expires);
            assert.equal(mail(0)[1].expires,expires);
          }
          if (legacy) init.body = JSON.stringify({client:JSON.parse(init.body).client});
        }
        if (legacy && url.endsWith("/federate") && typeof init.body !== "string")
          return Response.json({}, {status:400});
        const dest = new URL(url).hostname === "office1.test" ? 1 : 0;
        const response = await office.fetch(new Request(url,init),envs[dest],checks);
        if (url.endsWith("/federate")) {
          calls++;
          if (typeof init.body === "string") captured = JSON.parse(init.body);
          else {
            compact++;
            assert.equal(init.headers["Content-Type"],"application/octet-stream");
            const frame = Buffer.from(init.body);
            const split = frame.indexOf(10);
            captured = {...JSON.parse(frame.subarray(0,split)),event:frame.subarray(split+1).toString("hex")};
            assert.equal(JSON.stringify(captured).length - frame.length, captured.event.length/2 + 10);
          }
          assert.ok(!JSON.stringify(captured).includes(phone.device) && !JSON.stringify(captured).includes(account));
          if (lose) {
            lose = false;
            return Response.json({...await response.json(),signature:"00".repeat(64)});
          }
        }
        return response;
      });
      const pending = i => stores[i].sql.exec("SELECT * FROM office_peer_queue").toArray();
      const mail = i => stores[i].sql.exec("SELECT * FROM mail ORDER BY cursor").toArray();
      await dispatch(0)("grant",{account,device:other.device,role:"account-bridge"});
      const send = wire => request(phone,"deposit",wire,201,{to},dispatch(0));
      const before = await envelope(other);
      await send(before);
      assert.equal(pending(0).length,0);
      const consent = await enable(0,true);
      const receiving = await enable(1,true);
      await request(phone,"deposit",before,200,{to},dispatch(0));
      assert.equal(pending(0).length,0);
      const wire = await envelope(other);
      await send(wire);
      assert.equal(pending(0).length,1);
      assert.ok(stores[0].getAlarm() !== null && stores[0].getAlarm() <= pending(0)[0].due,
        "the durable wake is due by the time custody commits");
      await owners[0].alarm();
      assert.equal(mail(1).length,0);
      assert.equal(pending(0)[0].attempts,1);
      assert.equal(calls,0);
      redirect = false;
      stores[0].sql.exec("UPDATE office_peer_queue SET due=0");
      await owners[0].alarm();
      assert.equal(calls,0);
      assert.equal(pending(0)[0].attempts,2);
      wrongOffice = false;
      // Shorten again while the proof is being signed. The first proof must
      // never reach fetch, and a fresh attempt must still own the ticket.
      const sign = crypto.subtle.sign.bind(crypto.subtle);
      let revised;
      const signing = t.mock.method(crypto.subtle,"sign",async (...args) => {
        const proof = await sign(...args);
        if (!revised && new TextDecoder().decode(args[2]).includes("until-v1:")) {
          revised = Date.now() + 90000;
          await request({...other,account},"deposit",wire,200,{expires:revised},dispatch(0));
        }
        return proof;
      });
      stores[0].sql.exec("UPDATE office_peer_queue SET due=0");
      await owners[0].alarm();
      signing.mock.restore();
      assert.equal(mail(0)[1].expires,revised);
      assert.equal(calls,0);
      assert.equal(mail(1).length,0);
      assert.equal(pending(0)[0].attempts,3);
      stores[0].sql.exec("UPDATE office_peer_queue SET due=0");
      await owners[0].alarm();
      assert.equal(mail(1).length,1);
      assert.equal(hex(new Uint8Array(mail(1)[0].wire)),hex(wire));
      assert.equal(mail(1)[0].expires,mail(0)[1].expires);
      assert.equal(pending(0)[0].attempts,4);
      assert.equal(pending(1).length,0);
      assert.ok(await hint() < 0);
      assert.equal((await relayRequest({...captured,recipient:other.device})).status,403);
      assert.equal((await relayRequest({...captured,expires:captured.expires+1})).status,403);
      assert.equal((await relayRequest(captured,{Origin:"https://phone.test"})).status,403);
      stores[0].sql.exec("UPDATE office_peer_queue SET due=0");
      await owners[0].alarm();
      assert.equal(pending(0).length,0);
      assert.equal(mail(1).length,1);
      assert.equal(calls,2);
      assert.equal(compact,2);
      assert.ok(await hint() > 0);
      assert.equal(await hint(sibling),0);
      const beforeBatch = challenges;
      for (let i=0; i<4; i++) await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch,"reuse confirmed identity on a warm page");
      assert.equal(compact,6);
      assert.equal(mail(1).length,5);
      assert.equal(pending(0).length,0);
      lose = true;
      for (let i=0; i<2; i++) await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(pending(0).length,1);
      assert.equal(challenges,beforeBatch);
      await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch+1,"a successful sibling cannot mask a bad receipt");
      assert.equal(pending(0).length,1);
      stores[0].sql.exec("UPDATE office_peer_queue SET due=0");
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch+2,"retry requires a fresh challenge");
      assert.equal(pending(0).length,0);
      legacy = true;
      await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch+2);
      assert.equal(pending(0)[0].attempts,1,"retry a rejected warm frame after a downgrade");
      assert.equal(mail(1).length,8);
      stores[0].sql.exec("UPDATE office_peer_queue SET due=0");
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch+3);
      assert.equal(pending(0).length,0);
      assert.equal(mail(1).length,9,"the retry negotiated legacy framing");
      legacy = false;
      await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch+4,"legacy framing was not cached");
      const wall = Date.now();
      t.mock.method(Date,"now",()=>wall+61000);
      legacy = true;
      await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(challenges,beforeBatch+5,"refresh the pin and capabilities after expiry");
      assert.equal(calls,13);
      assert.equal(compact,11);
      assert.equal(mail(1).length,11);
      assert.equal(pending(0).length,0);
      legacy = false;
      const paused = await enable(1,false,receiving.revision);
      await send(await envelope(other));
      await owners[0].alarm();
      assert.equal(calls,14);
      assert.ok(await hint() < 0);
      assert.equal(mail(1).length,11);
      assert.equal(pending(0).length,0);
      await enable(1,true,paused.revision);
      await send(await envelope(other));
      await enable(0,false,consent.revision);
      await owners[0].alarm();
      assert.equal(calls,14);
      assert.equal(await hint(),0);
      assert.equal(pending(0).length,0);
      await dispatch(1)("revoke",{role:"account",account:recipient.account});
      assert.equal((await relayRequest(captured)).status,403);
    });
    await t.test("a direct copy wakes only the subscribed recipient and a retry cannot rearm it", async () => {
      const Account = accountClass(class {
        constructor(ctx) { this.ctx = ctx; }
      }, checks);
      const sender = openOfficeStorage(":memory:"), receiver = openOfficeStorage(":memory:");
      try {
        const inbox = new Account({storage:receiver, getWebSockets:()=>[]}, bindings);
        const outbox = new Account({storage:sender, getWebSockets:()=>[]}, {
          ...bindings, MAIL:{getByName(key) {
            assert.equal(key, recipient.account);
            return inbox;
          }},
        });
        const dispatch = async (action, body, expected = 200) => {
          const owner = body.account === account ? outbox : inbox;
          const [status, result] = await owner.handle(action, body);
          assert.equal(status, expected, action);
          return result;
        };
        for (const value of [account, recipient.account])
          await dispatch("grant",{account:value, role:"account"});
        for (const [store, device] of [
          [sender, sibling.device], [receiver, recipient.device], [receiver, other.device],
        ]) store.sql.exec("INSERT INTO alerts VALUES(?,?,?,?,NULL,0,?)", device, mailbox,
          JSON.stringify({inbox:"chat"}), "ab".repeat(16), crypto.randomUUID());
        const pending = store => store.sql.exec("SELECT device FROM alerts WHERE due IS NOT NULL")
          .toArray().map(row => row.device);
        const quiet = await envelope(phone, true);
        const flipped = quiet.slice();
        flipped.fill(0, 112, 120);
        assert.equal(checks.envelopeClass(flipped, mailbox), "Invalid");
        assert.equal(checks.envelopeClass(quiet, mailbox), "Quiet");
        const saved = await request(phone, "deposit", quiet, 201, {to}, dispatch);
        await request(phone, "deposit", quiet, 200, {to}, dispatch);
        assert.deepEqual(pending(sender), []);
        assert.deepEqual(pending(receiver), []);
        const page = await request(recipient, "read", null, 200, {after:0}, dispatch);
        assert.deepEqual(page.items.map(row => row.event), [hex(quiet)]);
        const wire = await envelope();
        const receipt = await request(phone, "deposit", wire, 201, {to}, dispatch);
        assert.ok(receipt.cursor > saved.cursor);
        assert.deepEqual(pending(sender), []);
        assert.deepEqual(pending(receiver), [recipient.device]);
        await request(recipient, "read", null, 200, {after:receipt.cursor}, dispatch);
        assert.deepEqual(pending(receiver), []);
        // Simulate the first timer firing, leaving only actual expiry work.
        for (const [owner, store] of [[inbox, receiver], [outbox, sender]]) {
          store.clearAlarm();
          await owner.alarm();
          assert.ok(store.getAlarm() > Date.now() + 60000);
        }
        const deadlines = [sender.getAlarm(), receiver.getAlarm()];
        await request(phone, "deposit", wire, 200, {to}, dispatch);
        assert.deepEqual(pending(receiver), []);
        assert.deepEqual([sender.getAlarm(), receiver.getAlarm()], deadlines);
        await dispatch("revoke",{account:recipient.account,role:"account"});
        assert.equal(receiver.sql.exec("SELECT COUNT(*) AS n FROM alerts").one().n, 0);
      } finally {
        sender.close();
        receiver.close();
      }
    });
    for (const role of ["bridge", "account-bridge"]) {
      await t.test(role + " preserves quiet custody and immediately alerts for the next reply", async () => {
        const Account = accountClass(class {
          constructor(ctx) { this.ctx = ctx; }
        }, checks);
        const storage = openOfficeStorage(":memory:");
        try {
          const office = new Account({ storage, getWebSockets: () => [] }, { ...bindings, MAIL_OVERFLOW: "reject" });
          const dispatch = async (action, body, expected = 200) => {
            const [status, value] = await office.handle(action, body);
            assert.equal(status, expected, action);
            return value;
          };
          await dispatch("grant", { account, role: "account" });
          await dispatch("grant", {
            account, device: relay.device, role, ...(role === "bridge" ? { mailbox } : {}),
          });
          // Establish an authorized account route before the first return.
          await request(phone, "deposit", await envelope(), 201, {}, dispatch);
          storage.sql.exec("INSERT INTO alerts VALUES(?,?,?,?,NULL,0,?)", phone.device, mailbox,
            JSON.stringify({ inbox: "chat" }), "ab".repeat(16), crypto.randomUUID());
          const deposit = (event, status) =>
            request({ ...relay, account }, "deposit", event, status, {}, dispatch);
          // A phone can receive desktop mail over LAN and the bridge can
          // return its own acknowledgement before the phone reconnects.
          const local = (event, status) => request(phone, "deposit", event, status, {}, dispatch);
          for (const [initial, echo] of [[deposit, local], [local, deposit]]) {
            const receipt = await envelope(phone, true);
            const saved = await initial(receipt, 201);
            assert.equal((await echo(receipt, 200)).cursor, saved.cursor);
            assert.equal(storage.sql.exec("SELECT due FROM alerts").one().due, null);
          }
          const quiet = await envelope(recipient, true);
          const first = await deposit(quiet, 201);
          assert.equal((await deposit(quiet, 200)).cursor, first.cursor);
          assert.equal(storage.sql.exec("SELECT due FROM alerts").one().due, null);
          const original = await envelope(recipient);
          const second = await deposit(original, 201);
          assert.ok(second.cursor > first.cursor);
          const queued = () => storage.sql.exec("SELECT due, revision FROM alerts").one();
          const pending = queued();
          assert.ok(pending.due > 0);
          await deposit(await envelope(phone, true), 201);
          assert.deepEqual(queued(), pending);
          // Consuming the first text must not suppress a second fresh text.
          const page = await request(phone, "read", null, 200, { after: second.cursor }, dispatch);
          await request(phone, "read", null, 200, { after: page.items.at(-1).cursor }, dispatch);
          assert.equal(queued().due, null);
          storage.clearAlarm();
          await office.alarm();
          const expiry = storage.getAlarm();
          assert.ok(expiry > Date.now() + 60000);
          assert.equal((await deposit(original, 200)).cursor, second.cursor);
          assert.equal(storage.getAlarm(), expiry, "a replay cannot schedule an empty alert alarm");
          await deposit(await envelope(recipient), 201);
          assert.ok(queued().due > 0);
          assert.ok(storage.getAlarm() < expiry);
          assert.notEqual(queued().revision, pending.revision);
          // A full mailbox must not rescan its retained ciphertext or arm
          // another push on every bridge retry. Reuse still wins at capacity.
          const sql = storage.sql, exec = sql.exec;
          const clock = Date.now;
          let scans = 0;
          const limits = [];
          office.mailFull = rows => limits.push(rows);
          const now = clock();
          try {
            Date.now = () => now;
            const limit = 256;
            const free = limit - exec("SELECT COUNT(*) AS n FROM mail").one().n;
            for (let i = 0; i < free; ++i)
              exec("INSERT INTO mail(mailbox,id,wire,expires) VALUES(?,?,?,?)", mailbox, "fill-"+i, new Uint8Array(4), now+30000);
            sql.exec = (query,...args) => {
              if (query.includes("SUM(length(wire))")) scans++;
              return exec(query,...args);
            };
            const blocked = await envelope(recipient);
            await deposit(blocked,507);
            storage.clearAlarm();
            storage.setAlarm(now+30000);
            for (let n=0;n<4;n++) await deposit(blocked,507);
            assert.equal(scans,1);
            assert.equal(storage.getAlarm(),now+30000);
            assert.deepEqual(limits,[true,true,true,true,true]);
            assert.equal((await deposit(quiet,200)).cursor,first.cursor);
            Date.now = () => now+30001;
            await deposit(blocked,201);
            assert.equal(scans,2);
          } finally { Date.now = clock; sql.exec = exec; }
        } finally {
          storage.close();
        }
      });
    }
    await t.test("default overflow expires first, evicts the minimum oldest prefix and fences replays", async () => {
      const Account = accountClass(class {
        constructor(ctx) { this.ctx = ctx; }
      }, checks);
      const storage = openOfficeStorage(":memory:");
      const { exec } = storage.sql;
      const reopen = () => new Account({ storage, getWebSockets: () => [] }, bindings);
      let office = reopen();
      const dispatch = async (action, body, expected = 200) => {
        const [status, value] = await office.handle(action, body);
        assert.equal(status, expected, action);
        return value;
      };
      const deposit = (event, status) => request(phone, "deposit", event, status, {}, dispatch);
      const count = () => exec("SELECT COUNT(*) AS n FROM mail").one().n;
      const now = Date.now();
      const fill = (id, size, expires = now + 60000) =>
        exec("INSERT INTO mail(mailbox,id,wire,expires) VALUES(?,?,zeroblob(?),?)", mailbox, id, size, expires);
      try {
        await dispatch("grant", { account, role: "account" });
        const original = await envelope();
        const first = await deposit(original, 201);
        exec("INSERT INTO transit_mail VALUES(?,?,?)", first.cursor, phone.device, 1);
        for (let i = 0; i < 254; i++) fill("fill-"+i, 20);
        fill("expired", 20, now - 1);
        const saved = await deposit(await envelope(), 201);
        assert.equal(count(), 256);
        assert.equal((await deposit(original, 200)).cursor, first.cursor);
        assert.equal(exec("SELECT COUNT(*) AS n FROM mail_retired").one().n, 0);
        const incoming = await envelope();
        storage.sql.exec = (query, ...args) => {
          if (query.startsWith("INSERT INTO mail(")) throw Error("injected insert failure");
          return exec(query, ...args);
        };
        await assert.rejects(deposit(incoming, 201), /injected insert failure/);
        storage.sql.exec = exec;
        assert.equal(count(), 256);
        assert.equal((await deposit(original, 200)).cursor, first.cursor);
        assert.equal(exec("SELECT COUNT(*) AS n FROM mail_retired").one().n, 0);
        const fresh = await deposit(incoming, 201);
        assert.ok(fresh.cursor > saved.cursor);
        assert.equal(count(), 256);
        assert.equal(exec("SELECT MIN(cursor) AS head FROM mail").one().head, first.cursor + 1);
        assert.equal(exec("SELECT COUNT(*) AS n FROM transit_mail").one().n, 0);
        office = reopen();
        storage.clearAlarm();
        await deposit(original, 410);
        assert.equal(storage.getAlarm(), null);
        assert.equal((await deposit(incoming, 200)).cursor, fresh.cursor);
        assert.equal(count(), 256);
        // A byte deficit requires two rows. A newer, larger row expires
        // sooner than either and must survive.
        exec("DELETE FROM mail");
        const large = await envelope();
        fill("one", 8, now+120000);
        fill("two", large.length, now+120000);
        fill("newer", 4*1024*1024 - large.length - 8);
        await deposit(large, 201);
        assert.equal(count(), 2);
        assert.equal(exec("SELECT id FROM mail ORDER BY cursor LIMIT 1").one().id, "newer");
        assert.equal(exec("SELECT COUNT(*) AS n FROM mail_retired").one().n, 3);
        exec("UPDATE mail_retired SET expires=?", now - 1);
        await office.alarm();
        assert.equal(exec("SELECT COUNT(*) AS n FROM mail_retired").one().n, 0);
      } finally { storage.close(); }
    });
    await t.test("a pending transit wake keeps the new mailbox urgent without losing repair", async () => {
      const Account = accountClass(class {
        constructor(ctx) { this.ctx = ctx; }
      }, checks);
      const config = { ...bindings, TRANSIT_NETWORK: [scope, relay.device].join(",") };
      const storage = openOfficeStorage(":memory:");
      const networkStorage = openOfficeStorage(":memory:");
      const current = [], legacy = [];
      const network = new Account({
        storage: networkStorage,
        getWebSockets: tag => tag === "inventory" ? [current, legacy] : [],
        getTags: socket => ["account/" + scope, "device/" + relay.device,
          ...(socket === current ? ["directional"] : [])],
        sendSocket: (socket, frame) => socket.push(frame),
      }, config);
      let unavailable = true;
      const writer = new Account({storage, getWebSockets: () => []}, {
        ...config, MAIL: { getByName: key => {
          assert.equal(key, scope);
          if (unavailable) throw Error("transit offline");
          return network;
        } },
      });
      const dispatch = async (action, body, expected = 200) => {
        const [status, result] = await writer.handle(action, body);
        assert.equal(status, expected, action);
        return result;
      };
      const pending = () => storage.sql.exec("SELECT COUNT(*) AS n FROM transit_wake").one().n;
      try {
        await dispatch("grant", {account, role:"account"});
        await request(phone, "directory", {transit:1, enabled:true, revision:0, network:scope}, 200, {}, dispatch);
        const deposit = async () => request(phone, "deposit", await envelope(), 201, {}, dispatch);
        await deposit();
        assert.equal(pending(), 1);
        unavailable = false;
        await deposit();
        assert.deepEqual(current, ["changed/" + mailbox]);
        assert.deepEqual(legacy, ["changed"]);
        assert.equal(pending(), 0);
        await deposit();
        assert.deepEqual(current, ["changed/" + mailbox, "mail/" + mailbox]);
        assert.deepEqual(legacy, ["changed", "changed/" + mailbox]);
        // A member forwarding to the account partition must also wake a
        // device subscription. Preserve the old scoped-bridge restriction.
        for (const [device, subscription] of [[phone.device, {inbox:"chat"}],[sibling.device, {}]])
          storage.sql.exec("INSERT INTO alerts VALUES(?,?,?,?,NULL,0,?)", device, mailbox,
            JSON.stringify(subscription), "ab".repeat(16), crypto.randomUUID());
        const fromRelay = async (action, body, expected) => {
          const [status, result] = action === "challenge"
            ? await network.handle(action, body)
            : await writer.handle(action, body, false, null, {id:scope});
          assert.equal(status, expected ?? 200, action);
          return result;
        };
        const viaFederation = await envelope(phone, true);
        const relayed = await request(relay, "deposit", viaFederation, 201, {}, fromRelay);
        assert.equal((await request(phone, "deposit", viaFederation, 200, {}, dispatch)).cursor, relayed.cursor);
        await request(relay, "deposit", await envelope(recipient, true), 201, {}, fromRelay);
        assert.equal(storage.sql.exec("SELECT COUNT(*) AS n FROM alerts WHERE due IS NOT NULL").one().n, 0);
        await request(relay, "deposit", await envelope(recipient), 201, {}, fromRelay);
        const queued = () => storage.sql.exec("SELECT due, revision FROM alerts WHERE due IS NOT NULL").toArray().slice();
        const reply = queued();
        await request(relay, "deposit", await envelope(recipient, true), 201, {}, fromRelay);
        assert.deepEqual(queued(), reply, "a later receipt must neither cancel nor postpone the reply");
        assert.deepEqual(storage.sql.exec("SELECT device FROM alerts WHERE due IS NOT NULL")
          .toArray().map(row => row.device), [phone.device]);
      } finally {
        storage.close();
        networkStorage.close();
      }
    });
    await t.test("a stalled direct copy cannot suppress committed mailbox wakes", async () => {
      const storage = openOfficeStorage(":memory:");
      const Account = accountClass(class {
        constructor(ctx) { this.ctx = ctx; }
      }, checks);
      const entered = Promise.withResolvers();
      const release = Promise.withResolvers();
      const hints = [];
      const channel = { readyState: 1 };
      const writer = new Account({
        storage,
        getWebSockets: tag => tag === "inventory" || tag === "mail/" + mailbox ? [channel] : [],
        getTags: () => ["directional", "device/" + relay.device],
        sendSocket: (_, frame) => hints.push(frame),
      }, {
        ...bindings,
        TRANSIT_NETWORK: [scope, relay.device].join(","),
        MAIL: { getByName: key => {
          if (key === scope) return { transitChanged: (_, id) => hints.push("transit/" + id) };
          assert.equal(key, recipient.account);
          return { handle: () => { entered.resolve(); return release.promise; } };
        } },
      });
      const dispatch = async (action, body, expected = 200) => {
        const [status, result] = await writer.handle(action, body);
        assert.equal(status, expected, action);
        return result;
      };
      try {
        await dispatch("grant", { account, role: "account" });
        await request(phone, "directory", { transit: 1, enabled: true, revision: 0,
          network: scope }, 200, {}, dispatch);
        hints.length = 0;
        const event = await envelope();
        const submit = () => request(phone, "deposit", event, 503, { to }, dispatch);
        const first = submit();
        let beforeRelease;
        try {
          await Promise.race([entered.promise, first]);
          beforeRelease = [...hints];
        } finally {
          release.resolve([503, {}]);
          await first;
        }
        assert.deepEqual(beforeRelease.sort(), ["changed", "changed/" + mailbox, "transit/" + mailbox]);
        await submit();
        assert.equal(hints.length, 3);
        assert.equal(storage.sql.exec("SELECT COUNT(*) AS n FROM mail").one().n, 1);
        assert.equal(storage.sql.exec("SELECT COUNT(*) AS n FROM transit_wake").one().n, 0);
      } finally {
        storage.close();
      }
    });
    const { mailRequest, mailProof } = await import("../../packages/web-protocol/office-request.js");
    const fetch = t.mock.method(globalThis, "fetch", (url, init) => {
      assert.equal(url.origin, "https://office.test");
      return worker.dispatchFetch(url.href, init);
    });
    const browser = async (sender, peer) => {
      const target = await address(peer.account ?? account, peer.device);
      const office = {
        url: "https://office.test",
        key: account,
        recipient: {
          account: target.slice(0, 32),
          public: { ed25519_pub: bytes(peer.device, 32) },
        },
      };
      const device = { signing: sender.keys, certificate: { signature: bytes(sender.certificate, 64) } };
      const args = [office, device, sender.account ?? account, mailbox];
      return {
        deposit: value => mailRequest(...args, "deposit", value),
        read: () => mailRequest(...args, "read", 0),
        proof: value => mailProof(...args, "deposit", value),
      };
    };
    try {
      const origin = await browser(phone, recipient);
      const destination = await browser(recipient, phone);
      const direct = await envelope();
      const proof = await origin.proof(direct);
      assert.equal(proof.to, to);
      await post("deposit", { ...proof, to: await address(recipient.account, sibling.device) }, 403);
      assert.deepEqual((await destination.read()).items, []);
      const token = "ab".repeat(16);
      const notify = data => request(recipient, "mobile", { inbox: 1, ...data });
      await notify({
        op: "subscribe", token, previous: null, targets: [[mailbox, "cd".repeat(16)]],
        subscription: { endpoint, keys: { auth: Buffer.alloc(16).toString("base64url"), p256dh: pushKey } },
      });
      await notify({ op: "test", previous: token });
      const acceptedDirect = await origin.deposit(direct);
      assert.equal((await origin.deposit(direct)).cursor, acceptedDirect.cursor);
      await t.test("Worker alarms dispatch a self-test and one direct alert without following redirects", async t => {
        await t.waitFor(() => assert.equal(pushes.length, 2), { timeout: 8000 });
        await notify({ op: "unsubscribe", previous: token });
        for (const push of pushes) assert.deepEqual(push, {
          url: endpoint, method: "POST", signed: true, encoding: "aes128gcm", bytes: 4096,
        });
      });
      const delivered = await destination.read();
      assert.deepEqual(delivered.items.map(row => row.event), [hex(direct)]);
      assert.equal(delivered.items[0].id, acceptedDirect.id);
      const reply = await envelope(recipient);
      await destination.deposit(reply);
      assert.equal((await origin.read()).items.at(-1).event, hex(reply));
    } finally {
      fetch.mock.restore();
    }
    assert.deepEqual((await inventory(relay)).mailboxes, []);
    await post("revoke", { account: recipient.account, role: "account" });
    await request(phone, "deposit", await envelope(), 201, { to });
    await post("grant", { account: recipient.account, role: "account" });
    assert.equal((await request(recipient, "read")).items.length, 2);
    assert.equal(pushes.length, 2, "no redirects or alerts after unsubscribe");
    const old = await envelope();
    assert.equal((await post("challenge", context(phone, mailbox))).transit, 1);
    assert.equal((await request(phone, "directory", { transit: 1 })).enabled, false);
    await request(phone, "deposit", old, 201);
    assert.deepEqual((await inventory(relay)).mailboxes, []);
    assert.equal((await consent(true, 0)).connected, false);
    await request(phone, "deposit", old);
    assert.deepEqual((await inventory(relay)).mailboxes, []);
    const current = await envelope();
    const accepted = await request(phone, "deposit", current, 201);
    assert.deepEqual(await inventory(relay), {
      network: scope,
      mailboxes: [mailbox],
      denied: [],
    });
    await worker.dispose();
    worker = start(other);
    await post("challenge", context(relay, control), 403);
    assert.deepEqual((await inventory(other)).mailboxes, [mailbox]);
    const page = await request(other, "read");
    assert.deepEqual(
      page.items.map((item) => item.id),
      [accepted.id],
    );
    assert.equal(
      (await request(phone, "deposit", current)).expires,
      accepted.expires,
    );
    assert.equal(page.items[0].expires,undefined);
    const [proof] = (await request(other,"read",null,200,{lifetime:1})).items;
    assert.equal(proof.expires,accepted.expires);
    assert.match(proof.signature,/^[0-9a-f]{128}$/);
    const end = Date.now()+120_000;
    const reverse = await envelope();
    await request(phone,"deposit",reverse,403,{expires:end});
    await request(other,"deposit",reverse,410,{expires:Date.now()-1});
    const receipt = await request(other,"deposit",reverse,201,{expires:end});
    assert.equal(receipt.expires,end);
    assert.equal((await request(phone,"read")).items.filter(row => row.id === receipt.id).length, 1);
    assert.deepEqual(await request(other,"deposit",reverse,200,{expires:end+1}),receipt);
    assert.equal((await request(other,"deposit",reverse,200,{expires:end-1})).expires,end-1);
    await consent(false, 1);
    await request(other, "read", null, 403);
    await consent(true, 2);
    await request(phone, "deposit", await envelope(), 201);
    const next = await request(other, "read");
    assert.equal(next.items.length, 1);
    assert.notEqual(next.items[0].id, accepted.id);
    const state = sender => request(sender,"directory",{transit:1});
    const change = (sender,scopeName,enabled,prior,status=200) =>
      request(sender,"directory",{transit:2,scope:scopeName,network:scope,enabled,
        accountRevision:prior.accountRevision,revision:prior.revision},status);
    const first = await state(phone);
    assert.equal(first.followsAccount,false);
    const before = await state(sibling);
    assert.equal(before.enabled,false);
    const oldSibling = await envelope();
    await request(sibling,"deposit",oldSibling,201);
    const stale = context(sibling,mailbox);
    const {nonce} = await post("challenge",stale);
    const pending = await envelope();
    const payload = await officeRequestText("deposit",account,sibling.device,mailbox,nonce,hex(await digest(pending)));
    const signature = await sibling.sign(text(payload));
    const on = await change(phone,"account",true,first);
    await post("deposit",{...stale,nonce,signature,event:hex(pending)},403);
    assert.equal(on.accountEnabled,true);
    await change(sibling,"account",false,before,409);
    await worker.dispose();
    worker = start(other);
    const inherited = await state(sibling);
    assert.equal(inherited.followsAccount,true);
    assert.equal(inherited.enabled,true);
    assert.equal(inherited.accountRevision,on.accountRevision);
    await request(sibling,"deposit",oldSibling);
    const shared = await request(sibling,"deposit",await envelope(),201);
    assert.deepEqual((await request(other,"read")).items.map(x=>x.id),[next.items[0].id,shared.id]);
    const off = await change(sibling,"device",false,inherited);
    assert.equal(off.followsAccount,false);
    assert.equal(off.accountEnabled,true);
    const stopped = await change(phone,"account",false,on);
    assert.equal(stopped.enabled,true);
    await change(phone,"account",true,stopped);
    assert.equal((await state(sibling)).enabled,false);
    await change(sibling,"follow",true,off,409);
    const live = await change(sibling,"follow",true,await state(sibling));
    assert.equal(live.followsAccount,true);
    await request(sibling,"deposit",await envelope(),201);
    const rows = (await request(other,"read")).items;
    assert.equal(rows.length,2);
    assert(!rows.some(row=>row.id===shared.id));
    await change(phone,"follow",true,await state(phone));
    assert.equal((await request(other,"read")).items.length,2);
    const stop = await change(sibling,"account",false,await state(sibling));
    assert.deepEqual((await inventory(other)).mailboxes,[]);
    await change(phone,"account",true,await state(phone));
    assert.equal((await state(sibling)).enabled,true);
    assert.deepEqual((await inventory(other)).mailboxes,[]);
    assert(!stop.enabled);
    await request(sibling,"deposit",await envelope(),201);
    assert.equal((await request(other,"read")).items.length,1);
    // Both endpoints independently authorize the same opaque conversation.
    // Their SQLite cursors are unrelated, including after a restart or withdrawal.
    const firstPage = await request(other,"read",null,200,{lifetime:1});
    const offset = firstPage.items[0].cursor;
    await change(recipient,"device",true,await state(recipient));
    const inbound = await envelope(recipient);
    const back = await request(recipient,"deposit",inbound,201);
    const forward = await request(sibling,"deposit",await envelope(),201);
    const both = await request(other,"read",null,200,{lifetime:1,after:offset});
    assert.deepEqual(both.items.map(row=>row.id).sort(),[back.id,forward.id].sort());
    assert.ok(both.items[0].cursor > offset && both.items[1].cursor > both.items[0].cursor);
    assert.deepEqual((await inventory(other)).mailboxes,[mailbox]);
    assert.equal((await request(other,"deposit",inbound)).id, back.id);
    // Native bridges round down to seconds. An exact echo can shorten the
    // matching row without designating either endpoint for a new write.
    const earlier = Math.floor((back.expires-1)/1000)*1000;
    await request(other,"deposit",inbound,410,{expires:Date.now()-1});
    const echo = await request(other,"deposit",inbound,200,{expires:earlier});
    assert.equal(echo.expires,earlier);
    assert.equal((await request(recipient,"deposit",inbound)).expires,earlier);
    const prior = await request(other,"read",null,200,{lifetime:1,after:offset});
    assert.deepEqual(prior.items.map(row=>row.cursor),both.items.map(row=>row.cursor));
    assert.equal(prior.items.find(row=>row.id===back.id).expires,earlier);
    await request(other,"deposit",await envelope(),403);
    await worker.dispose();
    worker = start(other);
    assert.deepEqual((await request(other,"read",null,200,{lifetime:1,after:offset})).items,prior.items);
    const expected = [];
    for (let i = 0; i < 13; ++i) {
      const writer = i % 2 ? recipient : sibling;
      expected.push((await request(writer,"deposit",await envelope(writer),201)).id);
    }
    const delivered = [];
    let after = both.items.at(-1).cursor;
    for (let i = 0; i < 4; i++) {
      const result = await request(other,"read",null,200,{after});
      assert.ok(result.items.length <= 8);
      for (const item of result.items) {
        assert.ok(item.cursor > after);
        delivered.push(item.id);
        after = item.cursor;
      }
      if (!result.more) break;
    }
    assert.deepEqual(delivered.sort(),expected.sort());
    await change(recipient,"device",false,await state(recipient));
    const remaining = await request(other,"read",null,200,{after:offset});
    assert.ok(remaining.items.every(item=>item.id !== back.id));
    assert.ok(remaining.items.some(item=>item.id === forward.id));
    assert.deepEqual((await request(other,"read",null,200,{after})).items,[]);
    await post("revoke", { account, device: phone.device });
    assert.equal((await state(sibling)).enabled,false);
    assert.deepEqual((await inventory(other)).mailboxes, []);
    await request(other, "read", null, 403);

    await t.test("an over-budget direct extension cannot advertise or change an unrouteable policy", async () => {
      await worker.dispose();
      bindings.ACCOUNT_KEYS = [account, ...Array.from({length: 7}, (_, i) =>
        (i + 1).toString().repeat(64))].join(",");
      worker = start(other);
      const directOnly = await post("challenge", context(recipient, mailbox));
      assert.equal(directOnly.direct, 1);
      assert.equal(directOnly.transit, undefined);
      await request(recipient, "directory", {transit: 1}, 403);
      await request(recipient, "directory", {
        transit: 1, enabled: true, revision: 0, network: scope,
      }, 403);
      assert.equal((await post("challenge", context(sibling, mailbox))).transit, 1);
      assert.deepEqual((await inventory(other)).mailboxes, []);
    });
  } finally {
    await worker.dispose();
    await rm(dir, { recursive: true, force: true });
  }
});

test("participant pushes are bound to one negotiated viewer and socket lifetime", async () => {
  const {attachOfficeSession,observeOffice} = await import("../../packages/web-protocol/office-request.js");
  const {leasePeer} = await import("../../pwa/src/office.ts");
  const route = {url:"https://test.example",key:"11".repeat(32)};
  const proof = {account:"22".repeat(32),device:"33".repeat(32),mailbox:"44".repeat(32)};
  const values = [];
  const open = capability => {
    const life = new AbortController();
    const read = attachOfficeSession(route,{...proof,participantStream:capability},
      {readyState:1},life.signal,() => life.abort());
    return version => read(JSON.stringify({participants:{version}}));
  };
  const listen = (scope,override) => observeOffice(route,proof.account,proof.device,
    override ?? proof.mailbox,scope,current => ({current,update:page=>values.push(page.version)}));
  open(undefined);
  assert.equal(listen("a"),undefined);
  const first = open(1);
  const recent = "55".repeat(32);
  const nodes = [{...route,participantOnly:true}];
  assert.equal(listen("a",recent),undefined);
  assert.equal(leasePeer(recent,proof.mailbox,nodes,{via:route,inRoster:true}),recent);
  assert.equal(leasePeer(recent,proof.mailbox,nodes,{inRoster:false}),recent);
  assert.equal(leasePeer(recent,undefined,nodes),recent);
  assert.equal(leasePeer(recent,proof.mailbox,[...nodes,route]),recent);
  const a = listen("a",leasePeer(recent,proof.mailbox,nodes));
  assert.ok(a?.current());
  assert.equal(listen("a",leasePeer(recent,proof.mailbox,nodes,{inRoster:true})),a);
  assert.equal(a,listen("a"));
  first(1);
  const b = listen("b");
  assert.ok(!a.current() && b.current());
  const next = open(1);
  assert.equal(b.current(),false);
  first(2);
  next(3);
  listen("c");
  next(4);
  assert.deepEqual(values,[1,4]);
});

test("foreground live mail overtakes a stalled scan without overlapping one chat", async () => {
  const { inboxQueue } = await import("../../pwa/src/office.ts");
  const observed = [];
  const blocked = [];
  const reader = inboxQueue(item => item.chat, (key,item) => {
    observed.push([key,item.chat]);
    return new Promise(resolve => blocked.push(resolve));
  });
  reader.set("history", {chat:"a"});
  reader.set("queued", {chat:"b"});
  reader.set("duplicate", {chat:"a"}, true);
  reader.set("live", {chat:"c"}, true);
  reader.set("third", {chat:"d"}, true);
  assert.deepEqual(observed, [["history","a"],["live","c"]]);
  blocked[1]();
  await Promise.resolve();
  assert.deepEqual(observed.at(-1), ["third","d"]);
  blocked[0]();
  await Promise.resolve();
  assert.deepEqual(observed.at(-1), ["duplicate","a"]);
  reader.clear();
  blocked[2]();
  blocked[3]();
  await Promise.resolve();
  assert.equal(observed.length, 4);
  reader.set("new", {chat:"b"});
  assert.deepEqual(observed.at(-1), ["new","b"]);
  blocked[4]();
});
