// Exercise the signed public office to native relay path with private TLS.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { createSocket } from "node:dgram";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer as httpServer } from "node:http";
import { connect, createServer } from "node:net";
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
import { fingerprint } from "../../packages/web-protocol/wire.js";
import {
  nativeOfficeAdapter,
  officeModules,
  prepareOffice,
  startOfficeRuntime,
} from "./pwa-office-fixture.mjs";

const dir = await mkdtemp(join(tmpdir(), "mesh-office-upstream-"));
const children = new Map();
const sockets = new Set();
const servers = [];
let worker;
let siblingWorker;
const binary = resolve(
  process.env.MESH_TALK_NODE ?? "target/debug/mesh-talk-node",
);
const gated = process.env.PWA_TEST_UPSTREAM_PHONE === "1";
const nativePublic = process.env.PWA_TEST_NATIVE_PUBLIC === "1";
const discover = nativePublic || process.env.PWA_TEST_UPSTREAM_DISCOVER === "1";
const testDirectory = discover && !nativePublic && !gated;
const broadcasts = testDirectory && process.env.PWA_TEST_LEGACY_DIRECTORY !== "1";
const transit = broadcasts && process.env.PWA_TEST_TRANSIT === "1";
const network = "4d544e31" + "31".repeat(28);
const viewer = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
const viewerId = hex(new Uint8Array(await crypto.subtle.exportKey("raw", viewer.publicKey)));
const accountKeys = await crypto.subtle.generateKey("Ed25519", false, [
  "sign",
  "verify",
]);
const account = hex(
  new Uint8Array(await crypto.subtle.exportKey("raw", accountKeys.publicKey)),
);
const mailbox = "4d544633" + "21".repeat(28);
const otherMailbox = "4d544633" + "42".repeat(28);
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

fixture: try {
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
  const tls = {
    key: await readFile(join(dir, "leaf.key")),
    cert: await readFile(join(dir, "leaf.pem")),
  };
  const endpoint = await prepareOffice(tls, listen);
  const signing = await crypto.subtle.generateKey("Ed25519", false, [
    "sign",
    "verify",
  ]);
  const device = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", signing.publicKey)),
  );
  async function relayProfile(name) {
    const grants = join(dir, name + "-grants.json");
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
    return {
      name,
      grants,
      port,
      discoveryPort,
      url: "http://127.0.0.1:" + port,
    };
  }
  const local = await relayProfile("relay");
  const { grants } = local;
  async function start(extra = [], relay = local) {
    const child = spawn(
      binary,
      [
        "--name",
        "Upstream fixture",
        "--keystore",
        join(dir, relay.name, "device"),
        "--password",
        "temporary",
        "--post-office",
        "--port",
        "0",
        "--discovery-port",
        String(relay.discoveryPort),
        "--office-http-port",
        String(relay.port),
        "--office-http-grants",
        relay.grants,
        ...(gated || testDirectory ? ["--bridge"] : []),
        ...extra,
      ],
      { stdio: ["ignore", "ignore", "inherit"] },
    );
    children.set(child, once(child, "exit"));
    const identity = await awaitValue(async () => {
      assert.equal(child.exitCode, null, "Native relay exited during startup");
      try {
        const res = await fetch(relay.url + "/v1/identity", {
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
    relay.key = identity.publicKey;
    return child;
  }
  await stop(await start());
  const replica = discover && await relayProfile("replica");
  if (replica) await stop(await start([], replica));
  const rules = [{ role: "revocation-source", account, key: account }];
  let publicRelay;
  if (nativePublic) {
    publicRelay = await relayProfile("public");
    await stop(await start(["--office-http-public"], publicRelay));
    endpoint.key = publicRelay.key;
    endpoint.worker = nativeOfficeAdapter(publicRelay.url);
  } else {
    worker = endpoint.worker = await createWorker(endpoint, "worker");
  }
  async function createWorker(target, name) {
    return startOfficeRuntime({
      source: await officeModules(),
      resourcePersistencePath: join(dir, name),
      bindings: {
        ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
        ACCOUNT_KEYS: testDirectory ? [account, viewerId].join(",") : account,
        ...(transit ? { TRANSIT_NETWORK: [network,local.key,replica.key].join(",") } : {}),
        ...(testDirectory ? { DIRECTORY_BRIDGES: [account, local.key, ...(broadcasts ? [replica.key] : [])].join(",") } : {}),
        PWA_ORIGIN: "https://phone.test",
        NODE_SIGNING_PKCS8: target.secret,
      },
    });
  }
  const call = (action, body, authorization, target = endpoint) =>
    target.worker.dispatchFetch("https://office.test/v1/" + action, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(authorization ? { Authorization: admin } : {}),
      },
      body: JSON.stringify({ account, ...body }),
    });

  async function grant(rule) {
    if (nativePublic) rules.push({ account, ...rule });
    else assert.equal((await call("grant", rule, true)).status, 200);
  }

  for (const key of [device, local.key])
    await grant({ role: "bridge", device: key, mailbox });
  async function enrollPhone(account, issuer = accountKeys) {
    const keys = await crypto.subtle.generateKey("Ed25519", false, [
      "sign",
      "verify",
    ]);
    const ed = new Uint8Array(
      await crypto.subtle.exportKey("raw", keys.publicKey),
    );
    const exchange = await crypto.subtle.generateKey("X25519", false, [
      "deriveBits",
    ]);
    const x = new Uint8Array(
      await crypto.subtle.exportKey("raw", exchange.publicKey),
    );
    const device = hex(ed);
    const sign = async (key, message) =>
      new Uint8Array(await crypto.subtle.sign("Ed25519", key, message));
    const certificate = await sign(
      issuer.privateKey,
      concat(text("mesh-talk-device-cert-v1"), bytes(account, 32), ed),
    );
    if (issuer === accountKeys)
      await grant({
        role: "device",
        mailbox,
        device,
        certificate: hex(certificate),
      });
    const prefix = (value) => {
      const length = new Uint8Array(4);
      new DataView(length.buffer).setUint32(0, value.length);
      return concat(length, value);
    };
    const userId = await fingerprint("mesh-talk-id-v1", ed);
    const announce = {
      user_id: userId,
      ed25519_pub: [...ed],
      x25519_pub: [...x],
      name: "Phone",
      tcp_port: 443,
      post_office: false,
      account_cert: {
        account_ed25519_pub: [...bytes(account, 32)],
        device_ed25519_pub: [...ed],
        signature: [...certificate],
      },
      sig: [
        ...(await sign(
          keys.privateKey,
          concat(
            text("mesh-talk-announce-v1"),
            prefix(text(userId)),
            ed,
            x,
            prefix(text("Phone")),
            Uint8Array.of(1, 187, 0),
            prefix(bytes(account, 32)),
          ),
        )),
      ],
    };
    async function renew({
      tamper = false,
      invalidAnnouncement = false,
      watchTag,
      target = "ab".repeat(16),
      route = mailbox,
      post = call,
    } = {}) {
      const lease = JSON.stringify({
        account,
        mailbox: route,
        device,
        target,
        announce: invalidAnnouncement
          ? { ...announce, name: "Unsigned name" }
          : announce,
        expires: Math.floor(Date.now() / 1000) + 15,
      });
      const watch =
        watchTag &&
        JSON.stringify([Math.floor(Date.now() / 1000) + 3600, [watchTag]]);
      const watchSignature =
        watch &&
        hex(
          await sign(
            keys.privateKey,
            text("mesh-talk-office-watch-v2\n" + lease + "\n" + watch),
          ),
        );
      const packet = JSON.stringify({
        watch,
        watchSignature,
        lease: tamper ? lease.replace('"Phone"', '"Other phone"') : lease,
        signature: hex(
          await sign(
            keys.privateKey,
            text("mesh-talk-office-presence-v1\n" + lease),
          ),
        ),
      });
      const scope = {
        account,
        mailbox: route,
        device,
        certificate: hex(certificate),
      };
      const challenge = await post("challenge", scope);
      assert.equal(challenge.status, 200);
      const { nonce } = await challenge.json();
      const proof = await officeRequestText(
        "presence",
        account,
        device,
        route,
        nonce,
        hex(await digest(text(packet))),
      );
      const reply = await post("presence", {
        ...scope,
        packet,
        nonce,
        signature: hex(await sign(keys.privateKey, text(proof))),
      });
      assert.equal(reply.status, tamper ? 403 : 200);
      if (reply.ok) return reply.json();
    }
    return {
      device,
      userId,
      renew,
      signing: keys,
      exchange,
      public: { ed25519_pub: ed, x25519_pub: x },
      certificate: hex(certificate),
    };
  }
  const phone = gated || discover ? await enrollPhone(account) : undefined;
  const wrongPhone = gated && !discover ? await enrollPhone(account) : undefined;
  if (gated) {
    await writeFile(
      grants,
      JSON.stringify([
        { role: "bridge", account, device, mailbox },
        { role: "account", account },
        { role: "account-bridge", account, device: local.key },
        { role: "revocation-source", account, key: account },
      ]),
    );
  }

  async function deposit(
    post = call,
    route = mailbox,
    author = { device, signing },
    sealed,
    onReceipt,
  ) {
    const wire = sealed ?? (await fixtureEnvelope(route, author));
    const scope = {
      account: author.account ?? account,
      device: author.device,
      mailbox: route,
      certificate: author.certificate,
    };
    const challenge = await post("challenge", scope);
    assert.equal(challenge.status, 200);
    const { nonce } = await challenge.json();
    const proof = await officeRequestText(
      "deposit",
      scope.account,
      author.device,
      route,
      nonce,
      hex(await digest(wire)),
    );
    const operation = await post("deposit", {
      ...scope,
      nonce,
      event: hex(wire),
      signature: hex(
        new Uint8Array(
          await crypto.subtle.sign(
            "Ed25519",
            author.signing.privateKey,
            text(proof),
          ),
        ),
      ),
    });
    const value = await operation.text();
    assert.ok([200, 201].includes(operation.status), value);
    if (onReceipt) onReceipt(JSON.parse(value));
    return hex(wire.subarray(0, 32));
  }
  async function fixtureEnvelope(route, author) {
    const body = crypto.getRandomValues(new Uint8Array(540));
    const fields = new Uint8Array(108 + body.length);
    fields.set(bytes(route, 32));
    fields.set(bytes(author.device, 32), 32);
    fields.set(body.subarray(0, 8), 64);
    new DataView(fields.buffer).setBigUint64(100, BigInt(body.length), true);
    fields.set(body, 108);
    const domain = text("mesh-talk-event-v1");
    const id = await digest(concat(domain, fields));
    const signature = new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        author.signing.privateKey,
        concat(domain, id),
      ),
    );
    return concat(
      id,
      fields,
      Uint8Array.of(64, 0, 0, 0, 0, 0, 0, 0),
      signature,
    );
  }
  const settings = join(dir, "upstream.json");
  const upstream = {
    url: endpoint.office,
    key: endpoint.key,
    account,
    mailbox,
    ca_der: join(dir, "ca.der"),
    publish: true,
    ...(gated ? { start_on_phone: phone.device } : {}),
  };
  const scope = { account, device, mailbox };
  const relayPost = (relay) => (action, body) =>
    fetch(relay.url + "/v1/" + action, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ ...scope, ...body }),
      signal: AbortSignal.timeout(2000),
    });
  const localPost = relayPost(local);
  async function read(
    post = localPost,
    after = 0,
    route = mailbox,
    author = { device, signing },
  ) {
    const scope = {
      account: author.account ?? account,
      device: author.device,
      mailbox: route,
      certificate: author.certificate,
    };
    const challenge = await post("challenge", scope);
    assert.equal(challenge.status, 200);
    const { nonce } = await challenge.json();
    const proof = await officeRequestText(
      "read",
      scope.account,
      author.device,
      route,
      nonce,
      `page-v1:${after}`,
    );
    const signature = hex(
      new Uint8Array(
        await crypto.subtle.sign(
          "Ed25519",
          author.signing.privateKey,
          text(proof),
        ),
      ),
    );
    const result = await post("read", {
      ...scope,
      after,
      nonce,
      signature,
    });
    assert.equal(result.status, 200);
    return result.json();
  }
  if (discover) {
    const third = await relayProfile("third");
    await stop(await start([], third));
    for (const relay of [local, replica, third]) {
      await writeFile(
        relay.grants,
        JSON.stringify([
          { role: "account", account },
          ...(testDirectory && !broadcasts ? [{role:"account",account:viewerId}] : []),
          ...(broadcasts && !transit && relay === third ? [
            { role: "account", account: viewerId },
            { role: "account-bridge", account: viewerId, device: relay.key },
            { role: "revocation-source", account: viewerId, key: endpoint.key },
          ] : []),
          { role: "account-bridge", account, device: relay.key },
          { role: "revocation-source", account, key: endpoint.key },
          ...[mailbox, otherMailbox].map((mailbox) => ({
            role: "bridge",
            account,
            device,
            mailbox,
          })),
        ]),
      );
      await grant({ role: "account-bridge", device: relay.key });
    }
    await grant({ role: "account" });
    if (nativePublic) {
      await writeFile(publicRelay.grants, JSON.stringify(rules));
      await start(["--office-http-public"], publicRelay);
    }
    const { mailbox: _, ...config } = upstream;
    await writeFile(settings, JSON.stringify({ ...config, discover: true, ...(broadcasts ? {federate_presence:true} : {}) }));
    const args = ["--office-upstream", settings];
    if (transit) {
      const file = join(dir, "network.json");
      const { account: _account, ...transport } = config;
      await writeFile(
        file,
        JSON.stringify({
          ...transport,
          network,
          discover: true,
          publish: true,
        }),
      );
      args.push("--office-upstream", file);
    }
    const connector = await start(args);
    const secondConnector = await start(args, replica);
    // Only the fixture proxy can reach this logical authority. A direct
    // connection to its port cannot complete TLS.
    const proxy = httpServer();
    const proxyUrl = new URL(await listen(proxy));
    let connections = 0;
    proxy.on("connect", (request, downstream, head) => {
      assert.equal(request.url, proxyUrl.host);
      assert.equal(head.length, 0);
      const remote = connect(Number(new URL(endpoint.office).port), "127.0.0.1");
      downstream.on("error", () => remote.destroy());
      downstream.on("close", () => remote.destroy());
      remote.on("error", () => downstream.destroy());
      remote.on("close", () => downstream.destroy());
      remote.once("connect", () => {
        connections++;
        downstream.write("HTTP/1.1 200 Connection Established\r\n\r\n");
        downstream.pipe(remote).pipe(downstream);
      });
    });
    const thirdSettings = join(dir, "third.json");
    await writeFile(thirdSettings, JSON.stringify({
      ...config,
      discover: true,
      url: proxyUrl.origin,
      loopback_proxy_port: Number(proxyUrl.port),
    }));
    const thirdArgs = ["--office-upstream", thirdSettings];
    if (broadcasts && !transit) {
      await grant({ role: "account", account: viewerId });
      await grant({ role: "account-bridge", account: viewerId, device: third.key });
      const secondAccount = join(dir, "second-account.json");
      const primary = JSON.parse(await readFile(thirdSettings, "utf8"));
      await writeFile(secondAccount, JSON.stringify({ ...primary, account: viewerId }));
      thirdArgs.push("--office-upstream", secondAccount);
    }
    const thirdConnector = await start(thirdArgs, third);
    const thirdPost = relayPost(third);
    const secondPost = relayPost(replica);
    await awaitValue(
      () => endpoint.subscribed && endpoint.inventoryReads >= 3,
      "Empty account inventory",
    );
    if (testDirectory) {
      // Neither directory publisher has a mail grant for the viewer.
      // Only the third relay also bridges this account.
      await grant({account: viewerId, role:"account"});
      const signed = async (key, data) => hex(new Uint8Array(
        await crypto.subtle.sign("Ed25519",key,data)));
      const certificate = await signed(viewer.privateKey, concat(
        text("mesh-talk-device-cert-v1"),bytes(viewerId,32),bytes(phone.device,32)));
      const other = {account:viewerId,device:phone.device,certificate,mailbox:otherMailbox};
      assert.equal((await call("challenge", { account:viewerId,device:local.key,
        mailbox:"4d544633"+"00".repeat(28) })).status,403);
      const through = Math.floor(Date.now()/1000)+3600;
      const id = await fingerprint("mesh-talk-account-v1",bytes(account,32));
      const tag = hex(await digest(text(["mesh-talk-availability-audience-v1",viewerId,id,through].join("\n"))));
      const consent = ["mesh-talk-directory-participant-v2",viewerId,phone.device,1,through,tag,"dps"].join("\n");
      const grantProof = certificate + await signed(phone.signing.privateKey,text(consent));
      let sequence = 0;
      async function lookup(tamper=false) {
        const challenge = await call("challenge",other);
        assert.equal(challenge.status,200);
        const {nonce} = await challenge.json();
        const lease = ["mesh-talk-availability-lease-v1",viewerId,phone.device,1,through,
          "de".repeat(32),++sequence,Math.floor(Date.now()/1000)+15].join("\n");
        const packet = JSON.stringify({availability:2,lease,
          signature:await signed(phone.signing.privateKey,text(lease)),
          grants:[[tag,"dps",tamper ? "00".repeat(128) : grantProof]]});
        const proof = await officeRequestText("directory",viewerId,phone.device,
          otherMailbox,nonce,hex(await digest(text(packet))));
        const result = await call("directory",{...other,nonce,packet,
          signature:await signed(phone.signing.privateKey,text(proof))});
        assert.equal(result.status,tamper ? 403 : 200);
        return result.json();
      }
      if (broadcasts) assert.equal((await localPost("challenge",other)).status,403);
      await phone.renew({post:localPost});
      if (broadcasts) {
        await awaitValue(() => endpoint.broadcastUploads > 0, "Publication before a viewer request");
        await awaitValue(() => endpoint.broadcastDownloads > 0, "Propagation to a second pinned relay");
      }
      await lookup(true);
      const initial = await lookup();
      assert.equal(initial.coverage, broadcasts ? "federated" : "pending");
      assert.deepEqual(initial.proofs, []);
      if (!broadcasts) assert.equal(initial.peers, undefined);
      const peers = broadcasts ? initial.peers : await awaitValue(async () => {
        await delay(600);
        const result = await lookup();
        assert.deepEqual(result.proofs,[]);
        assert.equal(result.coverage, result.peers ? "answered" : "pending");
        return result.peers;
      },"Independent federated presence across different bridge accounts");
      assert.equal(peers.length,1);
      assert.equal(hex(Uint8Array.from(peers[0].announce.ed25519_pub)),phone.device);
      assert.ok(peers[0].expires_at_secs*1000>Date.now());
      if (broadcasts) {
        assert.equal((await localPost("challenge", other)).status, 403);
        assert.equal(endpoint.viewerForwards, 0);
        assert.equal(
          endpoint.broadcastUploads,
          1,
          "An import must not be echoed",
        );
        assert.equal(endpoint.socketBroadcastUploads, 1, "Publication reuses the inventory socket");
        assert.ok(endpoint.socketProofs > 0, "A negotiated connection returns fresh office proofs");
        console.log(
          "Two pinned offices exchanged a public lease before the first lookup. No viewer grant or forwarding.",
        );
        // This second phone is admitted only at the public office under a
        // different account. Its signed public watch must reach both LANs.
        const roaming = await enrollPhone(viewerId, viewer);
        assert.equal(
          (
            await secondPost("challenge", {
              ...other,
              device: roaming.device,
              certificate: roaming.certificate,
            })
          ).status,
          403,
        );
        const before = endpoint.broadcastDownloads;
        let mailboxPresence = false;
        if (!transit) {
          endpoint.trackSocketReply = (frame) => {
            if (frame.action === "presence-bridge" && frame.mailbox === mailbox &&
                frame.device === third.key && frame.status === 200)
              mailboxPresence = true;
          };
        }
        await roaming.renew({ watchTag: tag });
        await awaitValue(
          () => endpoint.broadcastDownloads >= before + 2,
          "Public registration pushed to both LANs",
        );
        if (!transit) {
          await awaitValue(() => mailboxPresence, "Mailbox presence over the account inventory socket");
          endpoint.trackSocketReply = undefined;
        }
        for (const post of [localPost, secondPost]) {
          const remote = await awaitValue(
            async () =>
              (await phone.renew({ post, target: roaming.userId })).peer,
            "Locally imported public phone announcement",
          );
          assert.equal(remote.announce.user_id, roaming.userId);
          assert.equal(
            hex(Uint8Array.from(remote.announce.ed25519_pub)),
            roaming.device,
          );
          assert.ok(remote.expires_at_secs * 1000 > Date.now());
          assert.deepEqual(Object.keys(remote).sort(), [
            "announce",
            "expires_at_secs",
          ]);
        }
        console.log(
          "Public-only phone was independently visible in both LAN directories without a LAN grant.",
        );
        // Both modes keep the original account inventory active. In transit
        // mode no LAN office has a viewer grant on either side.
        const author = { ...roaming, account: viewerId };
        if (transit) {
          const { federatedMailbox, wrapMail, openMail } =
            await import("../../packages/web-protocol/mailbox.js");
          const { startRatchet } = await import("../../pwa/src/ratchet.ts");
          const { prepareText, readReply } =
            await import("../../pwa/src/message.ts");
          const { makeReceipt, openReceipt } =
            await import("../../pwa/src/receipt.ts");
          const sender = {
            account: await fingerprint(
              "mesh-talk-account-v1",
              bytes(viewerId, 32),
            ),
            public: author.public,
          };
          const receiver = {
            account: await fingerprint(
              "mesh-talk-account-v1",
              bytes(account, 32),
            ),
            public: phone.public,
          };
          const out = await federatedMailbox(author, receiver);
          const incoming = await federatedMailbox(phone, sender);
          const separate = hex(out.id);
          assert.equal(hex(incoming.id), separate);
          const control = "4d544633" + "00".repeat(28);
          for (const outsider of [third.key, roaming.device])
            assert.equal(
              (
                await call("challenge", {
                  account: network,
                  device: outsider,
                  mailbox: control,
                })
              ).status,
              403,
            );
          for (const relay of [local, replica, third])
            assert.equal(
              (
                await call("challenge", {
                  account: viewerId,
                  device: relay.key,
                  mailbox: control,
                })
              ).status,
              403,
            );
          const choose = async (change = {}, status = 200, subject = author) => {
            const scope = {
              account: subject.account ?? account,
              device: subject.device,
              certificate: subject.certificate,
              mailbox: separate,
            };
            const { nonce, transit } = await (
              await call("challenge", scope)
            ).json();
            assert.equal(transit, 1);
            const packet = JSON.stringify({ transit: 1, ...change });
            const input = await officeRequestText(
              "directory",
              scope.account,
              scope.device,
              separate,
              nonce,
              hex(await digest(text(packet))),
            );
            const request = {
              ...scope,
              nonce,
              packet,
              signature: await signed(subject.signing.privateKey, text(input)),
            };
            const reply = await call("directory", request);
            assert.equal(reply.status, status);
            const state = reply.ok ? await reply.json() : null;
            assert.equal((await call("directory", request)).status, 403);
            return state;
          };
          const old = await deposit(call, separate, author);
          const initialPolicy = await choose();
          assert.deepEqual(initialPolicy, {
            network,
            revision: 0,
            enabled: false,
            accountEnabled: false,
            accountRevision: 0,
            followsAccount: true,
            connected: true,
          });
          await choose({ network: account, revision: 0, enabled: true }, 403);
          const consent = { network, transit:2,scope:"account",accountRevision:0,revision: 0, enabled: true };
          assert.equal((await choose(consent)).revision, 1);
          await choose(consent, 409);
          const sendState = await startRatchet(
            author.exchange,
            phone.public.x25519_pub,
            true,
          );
          const receiveState = await startRatchet(
            phone.exchange,
            author.public.x25519_pub,
            false,
          );
          const sent = await prepareText(
            author,
            receiver,
            sendState,
            sender.account,
            "Federated receipt fixture",
          );
          let expires;
          const inbound = await deposit(
            call,
            separate,
            author,
            await wrapMail(out, sent.event),
            receipt => {expires=receipt.expires;},
          );
          for (const post of [localPost, secondPost]) {
            await awaitValue(
              async () =>
                (await read(post, 0, separate, phone)).items.some(
                  (item) => item.id === inbound,
                ),
              "Transit without a viewer grant",
            );
            const ids = (await read(post, 0, separate, phone)).items.map(
              (item) => item.id,
            );
            assert.deepEqual(ids, [inbound]);
            assert(!ids.includes(old));
            // A duplicate is a read of existing custody. Crossing from HTTPS
            // to v3 can drop the subsecond fraction, never start a new month.
            const [{event}] = (await read(post,0,separate,phone)).items;
            await deposit(post,separate,phone,bytes(event,event.length/2),
              receipt=>assert.equal(receipt.expires,Math.floor(expires/1000)*1000));
          }
          const [first] = (await read(localPost, 0, separate, phone)).items;
          const inner = await openMail(
            incoming,
            bytes(first.event, first.event.length / 2),
          );
          const opened = await readReply(
            inner,
            phone,
            sender,
            receiver.account,
            receiveState,
            1,
          );
          assert.equal(opened.text, "Federated receipt fixture");
          const proof = await makeReceipt(
            phone,
            sender,
            receiver.account,
            opened,
          );
          const reply = await deposit(
            secondPost,
            separate,
            phone,
            await wrapMail(incoming, proof.event),
            receipt=>assert.equal(receipt.expires,Math.floor(expires/1000)*1000),
          );
          const returned = await awaitValue(
            async () =>
              (await read(call, 0, separate, author)).items.find(
                (item) => item.id === reply,
              ),
            "Return custody through a different LAN office",
          );
          await deposit(call,separate,author,bytes(returned.event,returned.event.length/2),
            receipt=>assert.equal(receipt.expires,Math.floor(expires/1000)*1000));
          const confirmed = await openReceipt(
            author,
            receiver,
            sender.account,
            await openMail(
              out,
              bytes(returned.event, returned.event.length / 2),
            ),
          );
          assert.equal(confirmed.eventId, sent.eventId);
          assert.equal(confirmed.logicalId, sent.logicalId);
          assert.equal(confirmed.clock, sent.clock);
          // Both participants can independently opt into the same conversation.
          // Neither member may bind the shared cursor to a single account.
          const other = await choose({}, 200, phone);
          const enabled = await choose(
            { network, revision: other.revision, enabled: true }, 200, phone,
          );
          assert.equal(enabled.enabled, true);
          const observed = [];
          endpoint.trackSocketReply = (frame) => {
            if (frame.mailbox === separate && ["read", "deposit"].includes(frame.action))
              observed.push([frame.action, frame.status]);
          };
          try {
            const left = await deposit(call, separate, phone);
            const right = await deposit(call, separate, author);
            for (const post of [localPost, secondPost]) {
              await awaitValue(async () => {
                const { items } = await read(post, 0, separate, phone);
                const ids = new Set(items.map((item) => item.id));
                return ids.has(left) && ids.has(right);
              }, "Both accounts reach each transit member on one shared mailbox");
            }
            assert.ok(observed.some(([action, status]) => action === "read" && status === 200));
            assert.ok(!observed.some(([, status]) => status === 403));
          } finally {
            endpoint.trackSocketReply = undefined;
          }
          await choose({ network, revision: enabled.revision, enabled: false }, 200, phone);
          assert.equal(
            (await choose({ network, revision: 1, enabled: false })).revision,
            2,
          );
          const privateMail = await deposit(call, separate, author);
          await choose({ network, revision: 2, enabled: true });
          const current = await deposit(call, separate, author);
          await awaitValue(
            async () =>
              (await read(localPost, 0, separate, phone)).items.some(
                (item) => item.id === current,
              ),
            "Resume in the new policy generation",
          );
          assert(
            !(await read(localPost, 0, separate, phone)).items.some(
              (item) => item.id === privateMail,
            ),
          );
          assert.equal(
            (
              await call(
                "revoke",
                { account: viewerId, device: author.device },
                true,
              )
            ).status,
            200,
          );
          assert.equal(
            (
              await call("challenge", {
                account: viewerId,
                device: author.device,
                certificate: author.certificate,
                mailbox: separate,
              })
            ).status,
            403,
          );
          console.log(
            "Two pinned transit members, no account grants, no history, verified recipient proof via a different office, signed opt-out, replay and withdrawal passed.",
          );
        } else {
          const separate = "4d544633" + "64".repeat(28);
          const inbound = await deposit(call, separate, author);
          await awaitValue(
            async () =>
              (await read(thirdPost, 0, separate, author)).items.some(
                (item) => item.id === inbound,
              ),
            "Second account inbound custody on the same pinned service",
          );
          const outbound = await deposit(thirdPost, separate, author);
          await awaitValue(
            async () =>
              (await read(call, 0, separate, author)).items.some(
                (item) => item.id === outbound,
              ),
            "Second account outbound custody on the same pinned service",
          );
          assert.deepEqual((await read(call, 0, separate, phone)).items, []);
          console.log(
            "Second account imported and exported independently on one pinned service.",
          );
        }
      }
      await call("revoke",{account:viewerId,device:phone.device},true);
      assert.equal((await call("challenge",other)).status,403);
      console.log("Cross-account directory matched a live LAN peer without a mail bridge and rejected tamper and revocation.");
    }
    const prior = await deposit(localPost);
    const unauthorized = await deposit(localPost, otherMailbox);
    const incoming = await deposit(call, mailbox, phone);
    if (gated) {
      assert.equal(
        (await read()).items.some((item) => item.id === incoming),
        false,
      );
      await phone.renew();
    }
    await awaitValue(async () => {
      return (
        (await read()).items.some((item) => item.id === incoming) &&
        (await read(secondPost)).items.some((item) => item.id === incoming) &&
        (await read(thirdPost)).items.some((item) => item.id === incoming)
      );
    }, "Three LAN profiles discover a mailbox after signed phone activity");
    const beforeBridgeDeposit = endpoint.inventoryReads;
    const fromBridge = await deposit();
    await awaitValue(async () => {
      return (await read()).items.some((item) => item.id === fromBridge);
    }, "Mailbox wake after a different bridge commits custody");
    assert.equal(endpoint.inventoryReads, beforeBridgeDeposit);
    const outgoing = await deposit(localPost);
    await awaitValue(async () => {
      return (await read(call)).items.some((item) => item.id === outgoing);
    }, "Local custody exported from the discovered route");
    await awaitValue(async () => {
      return (await read(secondPost)).items.some(
        (item) => item.id === outgoing,
      );
    }, "Second LAN profile imports the first LAN profile's bridged envelope");
    const reversed = await deposit(secondPost);
    await awaitValue(async () => {
      return (await read()).items.some((item) => item.id === reversed);
    }, "First LAN profile imports the second LAN profile's bridged envelope");
    await awaitValue(async () => {
      const ids = (await read(thirdPost)).items.map((item) => item.id);
      return ids.includes(outgoing) && ids.includes(reversed);
    }, "Third LAN office catches up from both other offices");
    const fromThird = await deposit(thirdPost);
    await awaitValue(async () => {
      return (await read()).items.some((item) => item.id === fromThird) &&
        (await read(secondPost)).items.some((item) => item.id === fromThird);
    }, "Third LAN office publishes to both other offices");
    assert.ok(connections >= 2, "HTTPS and WSS used the local proxy");
    await stop(thirdConnector);
    assert.deepEqual(
      (await read(call)).items.map((item) => item.id),
      [incoming, fromBridge, outgoing, reversed, fromThird],
    );
    assert.deepEqual((await read(call, 0, otherMailbox, phone)).items, []);
    assert.equal(endpoint.depositIds.includes(prior), false);
    assert.equal(endpoint.depositIds.includes(unauthorized), false);

    endpoint.blockUpgrade = true;
    assert.equal(
      endpoint.disconnectBridges(),
      transit ? 4 : 2,
      "One inventory socket per configured scope",
    );
    const duringDisconnect = await deposit(call, mailbox, phone);
    await awaitValue(async () => {
      return (
        (await read()).items.some((item) => item.id === duringDisconnect) &&
        (await read(secondPost)).items.some(
          (item) => item.id === duringDisconnect,
        )
      );
    }, "Both profiles recover custody over HTTPS after their live sockets disconnect");
    await stop(secondConnector);
    await stop(connector);
    const previous = await deposit(call, mailbox, phone);
    const another = await deposit(call, otherMailbox, phone);
    if (gated) await phone.renew({ route: otherMailbox });
    const resumed = await start(["--office-upstream", settings]);
    await awaitValue(async () => {
      const first = await read();
      const second = await read(localPost, 0, otherMailbox);
      return (
        first.items.some((item) => item.id === previous) &&
        second.items.some((item) => item.id === another)
      );
    }, "HTTPS recovery discovered a route and resumed an existing cursor");
    const reply = await deposit(localPost, otherMailbox);
    await awaitValue(async () => {
      return (await read(call, 0, otherMailbox, phone)).items.some(
        (item) => item.id === reply,
      );
    }, "Second mailbox forwarded independently");
    assert.deepEqual(
      (await read(call, 0, otherMailbox, phone)).items.map((item) => item.id),
      [another, reply],
    );
    await stop(resumed);

    endpoint.blockUpgrade = false;
    const socketReplies = [];
    endpoint.trackSocketReply = (reply) => socketReplies.push(reply);
    const watching = await start(["--office-upstream", settings]);
    const connected = await awaitValue(() => {
      return socketReplies.find(
        ({ connection, action, mailbox: scope, status }) =>
          action === "read" &&
          scope === mailbox &&
          status === 200 &&
          socketReplies.some(
            (reply) =>
              reply.connection === connection &&
              reply.action === "read" &&
              reply.mailbox === otherMailbox &&
              reply.status === 200,
          ),
      );
    }, "One authenticated connection reads two distinct mailboxes");
    const secondSocketDeposit = await deposit(localPost, otherMailbox);
    await awaitValue(
      () =>
        socketReplies.some(
          ({ connection, action, mailbox, status }) =>
            connection === connected.connection &&
            action === "deposit" &&
            mailbox === otherMailbox &&
            status === (nativePublic ? 200 : 201),
        ),
      "Second mailbox deposits on the existing account session",
    );
    if (!nativePublic) {
      assert.ok(socketReplies.some(reply => reply.connection === connected.connection &&
        reply.action === "challenge" && reply.mailbox === otherMailbox && reply.status === 200),
        "Mailbox proof travels on the authenticated connection");
    }
    assert.ok(
      (await read(call, 0, otherMailbox, phone)).items.some(
        (item) => item.id === secondSocketDeposit,
      ),
    );

    const httpsDeposits = [];
    endpoint.trackHttpDeposit = (id) => httpsDeposits.push(id);
    endpoint.dropNextSocketReceipt = true;
    const lost = await deposit(localPost);
    await awaitValue(
      () => httpsDeposits.includes(lost),
      "An ambiguous WSS deposit is retried over HTTPS with the original ID",
    );
    assert.equal(endpoint.depositIds.filter((id) => id === lost).length, 2);
    assert.equal(
      (await read(call)).items.filter((item) => item.id === lost).length,
      1,
    );
    const phoneScope = {
      device: phone.device,
      mailbox,
      certificate: phone.certificate,
    };
    assert.equal((await localPost("challenge", phoneScope)).status, 200);
    if (nativePublic) {
      const signature = hex(new Uint8Array(await crypto.subtle.sign(
        "Ed25519", accountKeys.privateKey,
        text(["mesh-talk-office-deny-v1", account, phone.device].join("\n")),
      )));
      assert.equal((await call("deny", { device: phone.device, signature })).status, 200);
    } else {
      assert.equal((await call("revoke", { device: phone.device }, true)).status, 200);
    }
    await awaitValue(
      async () => (await localPost("challenge", phoneScope)).status === 403,
      "Signed account revocation reached the LAN office",
    );
    await stop(watching);
    const parked = await start();
    assert.equal((await localPost("challenge", phoneScope)).status, 403);
    await stop(parked);
    console.log(
      "Native account WSS used one session for two mailboxes, retried a lost receipt, recovered over HTTPS and persisted revocation.",
    );
    break fixture;
  }
  const first = await deposit();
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
  const prior = await deposit(localPost);
  await stop(wrongPin);

  await writeFile(settings, JSON.stringify(upstream));
  const socketReads = [];
  endpoint.trackSocketRead = (cursor) => socketReads.push(cursor);
  const socketDeposits = [];
  endpoint.trackDeposit = (body) =>
    socketDeposits.push(body.event.slice(0, 64));
  const routes = ["--office-upstream", settings];
  let sibling;
  if (!phone) {
    sibling = await prepareOffice(tls, listen);
    siblingWorker = sibling.worker = await createWorker(sibling, "sibling");
    const rule = { role: "bridge", device: local.key, mailbox };
    assert.equal((await call("grant", rule, true, sibling)).status, 200);
    const path = join(dir, "sibling.json");
    await writeFile(
      path,
      JSON.stringify({ ...upstream, url: sibling.office, key: sibling.key }),
    );
    routes.push("--office-upstream", path);
  }
  const connector = await start(routes);
  const historical = [prior];
  if (phone) {
    await awaitValue(
      () => endpoint.subscribed && endpoint.presenceReads > 0,
      "Parked phone gate",
    );
    assert.deepEqual(
      (await read()).items.map((item) => item.id),
      [prior],
    );
    assert.deepEqual(socketReads, []);
    const before = endpoint.presenceReads;
    await wrongPhone.renew();
    await awaitValue(
      () => endpoint.presenceReads > before,
      "Wrong phone lease observed",
    );
    await phone.renew({ tamper: true });
    const readsBeforeInvalidAnnouncement = endpoint.presenceReads;
    await phone.renew({ invalidAnnouncement: true });
    await awaitValue(
      () => endpoint.presenceReads > readsBeforeInvalidAnnouncement,
      "Worker admitted lease with an invalid LAN announcement",
    );
    assert.deepEqual(
      (await read()).items.map((item) => item.id),
      [prior],
    );
    assert.deepEqual(socketReads, []);
    assert.deepEqual(endpoint.depositIds, []);
    historical.push(await deposit(localPost));
    await phone.renew();
  }
  await awaitValue(async () => {
    const page = await read();
    return page.items.some((item) => item.id === first);
  }, "Initial imported envelope");
  await awaitValue(() => endpoint.subscribed, "Native upstream WSS");
  const second = await deposit();
  const page = await awaitValue(async () => {
    const result = await read();
    return result.items.length === historical.length + 2 && result;
  }, "Envelope imported after a Worker wake");
  assert.deepEqual(
    page.items.map((item) => item.id),
    [...historical, first, second],
  );
  assert.equal(
    endpoint.depositIds.length,
    0,
    "Historical and imported mail stayed local",
  );
  assert.ok(socketReads.includes(0) && socketReads.includes(1));
  if (phone) {
    const before = endpoint.presenceReplies;
    const mailReads = socketReads.length;
    await phone.renew();
    await awaitValue(
      () => endpoint.presenceReplies > before,
      "Renewed phone lease returned a LAN directory result",
    );
    assert.equal(socketReads.length, mailReads);
  }
  const live = await deposit(localPost);
  await awaitValue(async () => {
    const page = await read(call);
    return page.items.some((item) => item.id === live);
  }, "Outbound custody over WSS");
  assert.deepEqual(socketDeposits, [live]);
  if (sibling) {
    await awaitValue(
      () => sibling.subscribed && sibling.depositIds.includes(live),
      "Independent public office receives local mail",
    );
    assert.deepEqual(sibling.depositIds, [live], "No cross-office transit");
  }

  endpoint.dropNextSocketReceipt = true;
  const disconnected = await deposit(localPost);
  await awaitValue(
    () => endpoint.depositIds.filter((id) => id === disconnected).length === 2,
    "Retry over HTTPS after loss of the WSS custody reply",
  );
  assert.deepEqual(socketDeposits, [live, disconnected]);
  assert.equal(
    (await read(call)).items.filter((item) => item.id === disconnected).length,
    1,
  );
  await stop(connector);
  if (phone) {
    // Revocation clears volatile leases. The LAN profile keeps its
    // approved activation and outbound boundary.
    await call("revoke", { device: wrongPhone.device }, true);
  }
  endpoint.blockUpgrade = true;
  const offlineSocket = await start(routes);
  // Lose the reply after the Worker commits custody. The connector must
  // resubmit the same envelope ID before advancing from durable local state.
  endpoint.historyMailbox = mailbox;
  endpoint.historyWires = [];
  const forwarded = await deposit(localPost);
  await awaitValue(
    () => endpoint.historyWires.length === 1,
    "Upstream commit with its reply lost",
  );
  await stop(offlineSocket);
  const resumedCursors = [];
  endpoint.trackRead = (cursor) => resumedCursors.push(cursor);
  endpoint.blockUpgrade = true;
  const reopened = await start([...routes.slice(2), ...routes.slice(0, 2)]);
  if (sibling) {
    await awaitValue(
      () => sibling.depositIds.includes(forwarded),
      "Healthy office progresses despite blocked peer upgrades",
    );
    assert.deepEqual(sibling.depositIds, [live, disconnected, forwarded]);
  }
  await awaitValue(() => resumedCursors.length, "Persisted upstream cursor");
  assert.ok([4, 5].includes(resumedCursors[0]));
  await awaitValue(
    () => endpoint.historyWires.length === 2,
    "Retry after restart with a lost upstream custody receipt",
  );
  assert.equal(endpoint.historyWires[0], endpoint.historyWires[1]);
  assert.deepEqual(
    (await read(call)).items.map((row) => row.id),
    [first, second, live, disconnected, forwarded],
  );
  const third = await deposit();
  await awaitValue(async () => {
    const page = await read();
    return page.items.some((item) => item.id === third);
  }, "HTTPS import with the socket blocked");
  const received = [
    ...historical,
    first,
    second,
    live,
    disconnected,
    forwarded,
    third,
  ];
  if (phone) {
    const signature = hex(
      new Uint8Array(
        await crypto.subtle.sign(
          "Ed25519",
          accountKeys.privateKey,
          text(`mesh-talk-office-deny-v1\n${account}\n${phone.device}`),
        ),
      ),
    );
    const denied = await localPost("deny", {
      device: phone.device,
      signature,
    });
    assert.equal(denied.status, 200);
    await stop(reopened);
    const upstreamRequests = endpoint.requests;
    const parked = await start(["--office-upstream", settings]);
    await deposit();
    const retained = await deposit(localPost);
    const head = await read();
    assert.equal(head.more, true);
    const tail = await read(localPost, head.items.at(-1).cursor);
    assert.equal(tail.more, false);
    assert.deepEqual(
      [...head.items, ...tail.items].map((item) => item.id),
      [...received, retained],
    );
    assert.equal(
      endpoint.requests,
      upstreamRequests,
      "Local revocation parked the upstream connector after restart",
    );
    await stop(parked);
  } else {
    const revoked = await call("revoke", { device: local.key }, true);
    assert.equal(revoked.status, 200);
    assert.equal(
      (await call("challenge", { device: local.key, mailbox })).status,
      403,
    );
    await deposit();
    assert.deepEqual(
      (await read()).items.map((item) => item.id),
      received,
    );
    await stop(reopened);
  }
  console.log(
    gated
      ? "Native phone lease gated both directions, excluded prior mail and retained activation after restart."
      : "Native upstream exchanged opaque custody over WSS, excluded historical mail, retried a lost receipt and recovered through HTTPS.",
  );
} finally {
  try {
    for (const child of children.keys()) await stop(child);
  } finally {
    for (const socket of sockets) socket.destroy();
    await Promise.all(
      servers.map((server) => new Promise((resolve) => server.close(resolve))),
    );
    await Promise.all([worker?.dispose(), siblingWorker?.dispose()]);
    await rm(dir, { recursive: true, force: true });
  }
}
