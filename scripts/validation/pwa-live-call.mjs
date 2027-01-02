// Real browser WebRTC over the local HTTPS/WSS Worker facade. No microphone
// permission, desktop account, public endpoint or production credentials.
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import {
  createHash,
  generateKeyPairSync,
  randomUUID,
  sign,
  X509Certificate,
} from "node:crypto";
import { once } from "node:events";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { createServer } from "node:net";
import { createSocket } from "node:dgram";
import { setTimeout as delay } from "node:timers/promises";
import {
  chromium,
  devices,
} from "../../frontend/node_modules/playwright/index.mjs";
import {
  nativeOfficeAdapter,
  officeModules,
  prepareOffice,
  startOfficeRuntime,
} from "./pwa-office-fixture.mjs";

const site = resolve(process.argv[2] ?? "tmp/site", "pwa");
const root = await mkdtemp(resolve("tmp/live-call-"));
let server, worker, native, exited, relay, stopped;
const browsers = [];
const natImage = process.env.MESH_TALK_TEST_NAT_IMAGE;
const nat = natImage ? (await import("./pwa-nat.mjs")).dualNat(natImage) : undefined;
const localPermissions = nat ? [] : ["local-network-access"];
const relayTest = !!nat || process.env.PWA_TEST_TURN === "1";
async function stopRelay() {
  if (relay && relay.exitCode === null && !relay.signalCode) relay.kill();
  await stopped;
}

const nativePublic = process.env.PWA_TEST_NATIVE_PUBLIC === "1";
const sockets = new Set();
try {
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
      "subjectAltName=IP:127.0.0.1",
      "-keyout",
      "key",
      "-out",
      "cert",
    ],
    { cwd: root, stdio: "ignore" },
  );
  const tls = {
    key: await readFile(join(root, "key")),
    cert: await readFile(join(root, "cert")),
  };
  const endpoint = await prepareOffice(tls, async (s) => {
    server = s;
    s.on("connection", (socket) => {
      sockets.add(socket);
      socket.once("close", () => sockets.delete(socket));
    });
    s.listen(0, "127.0.0.1");
    await once(s, "listening");
    return "https://127.0.0.1:" + s.address().port;
  });
  const origin = endpoint.office;
  const office = { key: endpoint.key, url: origin };
  const admin = "Bearer " + randomUUID();
  const keys = generateKeyPairSync("ed25519");
  const account = Buffer.from(
    keys.publicKey.export({ format: "jwk" }).x,
    "base64url",
  ).toString("hex");
  const pin = createHash("sha256")
    .update(
      new X509Certificate(tls.cert).publicKey.export({
        type: "spki",
        format: "der",
      }),
    )
    .digest("base64");
  if (nat) await nat.open(server.address().port);
  const launch = async () => chromium.launch({
    ...nat?.launch(browsers.length),
    args: [
      // The isolated Chromium 131 image gates Ed25519 and X25519 behind this flag.
      ...(nat ? ["--enable-blink-features=WebCryptoCurve25519", "--disable-features=WebRtcHideLocalIpsWithMdns"] : []),
      "--ignore-certificate-errors-spki-list=" + pin,
      "--autoplay-policy=no-user-gesture-required",
      "--use-fake-device-for-media-stream",
      "--use-fake-ui-for-media-stream",
    ],
  });
  const pages = [],
    ids = [];
  for (const model of ["iPhone 13", "iPad Pro 11"]) {
    if (nat || !browsers.length) browsers.push(await launch());
    const page = await browsers.at(-1).newPage({
      ...devices[model],
      serviceWorkers: "block",
    });
    pages.push(page);
    // Playwright fulfills the document, so Chromium treats the loopback
    // WebSocket as a local network request. Limit permission to this origin.
    if (!nat) await page.context().grantPermissions(localPermissions, { origin });
    page.setDefaultTimeout(12000);
    await page.route(origin + "/pwa/**", async (route) => {
      const name = new URL(route.request().url()).pathname.slice(5);
      if (!name)
        return route.fulfill({
          contentType: "text/html",
          body: "<!doctype html><title>Call</title>",
        });
      if (!/^[a-z0-9_-]+\.(js|wasm|css|html|png|webmanifest|svg)$/i.test(name))
        return route.abort();
      await route.fulfill({ path: join(site, name) });
    });
    await page.goto(origin + "/pwa/");
    ids.push(
      await page.evaluate(async () => {
        const { loadDevice } = await import("./device.js");
        const device = (window.device = await loadDevice());
        const raw = async (pair) =>
          Array.from(
            new Uint8Array(
              await crypto.subtle.exportKey("raw", pair.publicKey),
            ),
          );
        return {
          ed25519_pub: await raw(device.signing),
          x25519_pub: await raw(device.exchange),
        };
      }),
    );
  }
  assert.notDeepEqual(ids[0], ids[1]);
  const grants = ids.map((_, i) => {
    const pub = Buffer.from(ids[i].ed25519_pub);
    const certificate = sign(
      null,
      Buffer.concat([
        Buffer.from("mesh-talk-device-cert-v1"),
        Buffer.from(account, "hex"),
        pub,
      ]),
      keys.privateKey,
    ).toString("hex");
    return { account, device: pub.toString("hex"), role: "device", certificate };
  });
  let issuer;
  const issuerFile = join(root, "issuer.json");
  if (relayTest) {
    issuer = {
      urls: [],
      allowed_devices: grants.map(({ device }) => createHash("sha256")
        .update("mesh-talk-id-v1").update(Buffer.from(device, "hex")).digest("hex").slice(0, 32)),
      shared_secret: randomUUID(),
    };
    if (nat) {
      issuer.urls.push(nat.start(issuer.shared_secret));
    } else {
      const probe = createSocket("udp4");
      probe.bind(0, "127.0.0.1");
      await once(probe, "listening");
      const port = probe.address().port;
      await new Promise((done) => probe.close(done));
      issuer.urls.push("turn:127.0.0.1:" + port + "?transport=udp");
      await writeFile(join(root, "turn.conf"), [
        "listening-ip=127.0.0.1", "relay-ip=127.0.0.1", "listening-port=" + port,
        "no-tcp", "no-tls", "no-dtls", "no-cli", "no-tcp-relay", "no-multicast-peers",
        "allow-loopback-peers", "denied-peer-ip=0.0.0.0-255.255.255.255",
        "allowed-peer-ip=127.0.0.1", "realm=local.test", "use-auth-secret",
        "static-auth-secret=" + issuer.shared_secret, "relay-threads=1",
        "userdb=" + join(root, "turn.db"), "pidfile=" + join(root, "turn.pid"),
        "log-file=stdout", "",
      ].join("\n"), { mode: 0o600 });
      relay = spawn("turnserver", ["-c", join(root, "turn.conf")], { cwd: root, stdio: "ignore" });
      stopped = once(relay, "exit");
      await once(relay, "spawn");
    }
    await writeFile(issuerFile, JSON.stringify(issuer), { mode: 0o600 });
  }
  if (!nativePublic) {
    worker = endpoint.worker = startOfficeRuntime({
      source: await officeModules(),
      bindings: {
        ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
        ACCOUNT_KEYS: account,
        NODE_SIGNING_PKCS8: endpoint.secret,
        PWA_ORIGIN: origin,
        ...(relayTest ? { TURN_ISSUER_CONFIG: JSON.stringify(issuer) } : {}),
      },
    });
  }
  if (nativePublic) {
    for (const [i, page] of pages.entries()) {
      grants[i].mailbox = await page.evaluate(async (peer) => {
        const { federatedMailbox } = await import("./mailbox.js");
        const { hex } = await import("./wire.js");
        return hex((await federatedMailbox(window.device, { public: peer })).id);
      }, ids[1 - i]);
    }
    const rules = join(root, "grants.json");
    await writeFile(rules, JSON.stringify(grants));
    const probe = createServer().listen(0, "127.0.0.1");
    await once(probe, "listening");
    const port = probe.address().port;
    await new Promise((done) => probe.close(done));
    native = spawn(resolve(process.env.MESH_TALK_NODE ?? "target/debug/mesh-talk-node"), [
      "--name", "Live fixture", "--keystore", join(root, "relay/device"),
      "--password", "temporary", "--post-office", "--port", "0", "--discovery-port", "0",
      "--office-http-port", String(port), "--office-http-public",
      "--office-http-grants", rules, "--pwa-origin", origin,
      ...(relayTest ? ["--turn-issuer-config", issuerFile] : []),
    ], { stdio: ["ignore", "ignore", "inherit"] });
    exited = once(native, "exit");
    endpoint.worker = nativeOfficeAdapter("http://127.0.0.1:" + port);
    let identity;
    for (let i = 0; i < 100 && !identity && native.exitCode === null; i++) {
      try {
        const response = await endpoint.worker.dispatchFetch(origin + "/v1/identity", {
          method: "POST", headers: {}, body: JSON.stringify({ client: "00".repeat(32) }),
        });
        identity = await response.json();
      } catch {
        await delay(100);
      }
    }
    assert.ok(identity?.publicKey, "Native public relay must be ready");
    office.key = endpoint.key = identity.publicKey;
  }
  const replies = [],
    contacts = [];
  endpoint.trackSocketReply = (r) => replies.push(r);
  for (const [i, page] of pages.entries()) {
    const mailbox = await page.evaluate(
      async ({ account, office, peer }) => {
        const { liveCall } = await import("./live-call.js");
        const connection = (window.pc = new RTCPeerConnection({
          iceServers: [],
        }));
        const audio = (window.audio = new AudioContext());
        await audio.resume();
        const tone = audio.createOscillator(),
          out = audio.createMediaStreamDestination();
        tone.connect(out);
        tone.start();
        connection.addTrack(out.stream.getAudioTracks()[0], out.stream);
        const control = (window.control = new AbortController());
        window.call = await liveCall({
          device: window.device,
          office,
          peer,
          account,
          connection,
          signal: control.signal,
        });
        return window.call.mailbox;
      },
      { account, office, peer: ids[1 - i] },
    );
    const { certificate, device } = grants[i];
    const pub = Buffer.from(device, "hex");
    if (!nativePublic) {
      const grant = await worker.dispatchFetch("https://office.test/v1/grant", {
        method: "POST",
        headers: { Authorization: admin, "Content-Type": "application/json" },
        body: JSON.stringify({ ...grants[i], mailbox }),
      });
      assert.equal(grant.status, 200);
    } else assert.equal(mailbox, grants[i].mailbox);
    contacts.push(
      await page.evaluate(
        async ({ root, signature, device }) => {
          const { saveBinding } = await import("./device.js");
          const { phoneAnnouncement, verifyRecipient } =
            await import("./recipient.js");
          const certificate = {
            account_ed25519_pub: root,
            device_ed25519_pub: device,
            signature,
          };
          await saveBinding({
            gateway: "https://offline.invalid",
            source: { ed25519_pub: root, x25519_pub: root },
            certificate,
          });
          const announcement = await phoneAnnouncement(
            window.device,
            certificate,
            443,
            "Test phone",
          );
          return verifyRecipient(announcement, announcement.user_id);
        },
        {
          root: [...Buffer.from(account, "hex")],
          signature: [...Buffer.from(certificate, "hex")],
          device: [...pub],
        },
      ),
    );
    await page.evaluate(
      async ({ account, office, mailbox }) => {
        const { officeListener, mailProof } = await import("./office.js");
        window.listener = officeListener(
          () => {},
          (_, ready) => {
            window.ready = ready;
          },
        );
        window.listener.sync([
          {
            office,
            url: office.url,
            mailbox,
            scope: account,
            proof: () =>
              mailProof(
                office,
                window.device,
                account,
                mailbox,
                "events",
                '{"subscribe":true}',
              ),
          },
        ]);
      },
      { account, office, mailbox },
    );
    await page.waitForFunction(() => window.ready);
  }
  const [a, b] = pages;
  // Completion without a candidate cannot consume a remote permit.
  await assert.rejects(
    a.evaluate(
      async ({ office, account, peer }) => {
        const { liveCall } = await import("./live-call.js");
        const connection = {
          signalingState: "have-local-offer",
          iceGatheringState: "complete",
          localDescription: {
            type: "offer",
            sdp: "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n",
          },
        };
        const call = await liveCall({
          office,
          account,
          peer,
          device: window.device,
          connection,
          signal: new AbortController().signal,
        });
        await call.send("offer", "11".repeat(32));
      },
      { office, account, peer: ids[1] },
    ),
    /without a media candidate/,
  );
  assert.equal(replies.filter((r) => r.action === "live").length, 0);
  for (const [sender, receiver, kind] of [
    [a, b, "offer"],
    [b, a, "answer"],
  ]) {
    const visit = createHash("sha256").update(randomUUID()).digest("hex");
    await sender.evaluate(() => window.pc.setLocalDescription());
    await sender.waitForFunction(
      () => window.pc.iceGatheringState === "complete",
    );
    await receiver.evaluate(
      async (args) => {
        window.applySignal = await window.call.listen(...args);
      },
      [kind, visit],
    );
    await sender.evaluate((args) => window.call.send(...args), [kind, visit]);
    await receiver.evaluate(() => window.applySignal());
    await assert.rejects(
      receiver.evaluate(() => window.applySignal()),
      /already used/,
    );
  }
  if (nat) {
    // Use the same connection deadline as the foreground UI. Chromium
    // may keep checking after this deadline when no traffic can return.
    await Promise.all(pages.map(page => page.evaluate(async () => {
      const deadline = performance.now() + 20000;
      const pc = window.pc;
      window.attempted = false;
      while (performance.now() < deadline) {
        const stats = [...(await pc.getStats()).values()];
        window.attempted ||= stats.some(row => row.type === "candidate-pair" && row.requestsSent > 0);
        if (stats.some(row => row.selectedCandidatePairId)) throw Error("Direct ICE connected");
        await new Promise(resolve => setTimeout(resolve, 250));
      }
    })));
    for (const page of pages) {
      const result = await page.evaluate(async () => {
        const stats = [...(await window.pc.getStats()).values()];
        return {
          state: window.pc.iceConnectionState,
          attempted: window.attempted,
          selected: stats.some(row => row.selectedCandidatePairId),
          heard: stats.some(row => row.type === "inbound-rtp" && row.packetsReceived > 0),
        };
      });
      console.log("Direct ICE at foreground deadline", result);
      assert.ok(["checking", "failed", "disconnected"].includes(result.state));
      assert.ok(result.attempted);
      assert.ok(!result.selected && !result.heard);
    }
    nat.check(false);
    console.log("Direct ICE failed across the two isolated browser LANs.");
  } else {
    for (const page of pages) {
      await page.waitForFunction(async () => {
        const stats = await window.pc.getStats();
        const audio = [...stats.values()].find(
          (x) => x.type === "inbound-rtp" && x.kind === "audio",
        );
        if (!audio?.totalAudioEnergy) return false;
        window.first ??= audio.totalSamplesReceived;
        return audio.totalSamplesReceived > window.first;
      });
    }
  }

  assert.equal(
    replies.filter((r) => r.action === "live" && r.status === 200).length,
    4,
  );
  await b.evaluate(() => window.pc.setLocalDescription());
  await b.waitForFunction(() => window.pc.iceGatheringState === "complete");
  // A correctly signed offer cannot stand in for the expected answer.
  for (const scenario of ["wrong-kind", "expired", "cancelled"]) {
    const visit = createHash("sha256").update(randomUUID()).digest("hex");
    await a.evaluate(
      async ({ visit, scenario }) => {
        window.applySignal = await window.call.listen(
          scenario === "wrong-kind" ? "answer" : "offer",
          visit,
        );
      },
      { visit, scenario },
    );
    if (scenario === "cancelled")
      await a.evaluate(() => window.control.abort());
    await b.evaluate((visit) => window.call.send("offer", visit), visit);
    if (scenario === "expired") {
      // Let verification finish, then simulate resuming a suspended page
      // at the last asynchronous boundary before applying the description.
      await a.evaluate(() => {
        const decrypt = crypto.subtle.decrypt.bind(crypto.subtle);
        window.originalClock = Date.now;
        crypto.subtle.decrypt = async (...args) => {
          const result = await decrypt(...args);
          Date.now = () => window.originalClock() + 21000;
          crypto.subtle.decrypt = decrypt;
          return result;
        };
      });
    }
    await assert.rejects(
      a.evaluate(() => window.applySignal()),
      scenario === "cancelled"
        ? /AbortError|aborted/
        : scenario === "expired"
          ? /receiver expired/
          : /Invalid call description/,
    );
    if (scenario === "expired")
      await a.evaluate(() => {
        Date.now = window.originalClock;
      });
    assert.equal(await a.evaluate(() => window.pc.signalingState), "stable");
  }
  assert.equal(
    replies.filter((r) => r.action === "live" && r.status === 200).length,
    10,
  );
  // Leave during the device proof, after the mailbox envelope was sealed.
  await assert.rejects(
    b.evaluate(async (visit) => {
      const sign = crypto.subtle.sign.bind(crypto.subtle);
      crypto.subtle.sign = async (algorithm, key, data) => {
        const result = await sign(algorithm, key, data);
        if (key === window.device.signing.privateKey) window.control.abort();
        return result;
      };
      await window.call.send("offer", visit);
    }, createHash("sha256").update(randomUUID()).digest("hex")),
    /AbortError|aborted/,
  );
  assert.equal(replies.filter((r) => r.action === "live").length, 10);
  assert.equal(endpoint.deposits, 0);
  for (const page of pages)
    await page.evaluate(async () => {
      window.control.abort();
      window.listener.reset();
      window.pc.close();
      await window.audio.close();
    });
  // Use the installed application with two independent certified identities.
  // Only the account and chosen route are seeded. User actions establish
  // the receive windows and negotiate both visit IDs through the Worker.
  for (const [i, page] of pages.entries()) {
    await page.evaluate(
      async ({ peer, office }) => {
        const { localPreference } = await import("./outbox.js");
        await localPreference("last-recipient", peer);
        await localPreference("route/" + peer.account + "/" + peer.device, {
          office: { ...office, presence: true },
        });
      },
      { peer: contacts[1 - i], office },
    );
    await page.addInitScript(() => {
      window.opened = [];
      const NativePeer = window.RTCPeerConnection;
      window.RTCPeerConnection = class extends NativePeer {
        constructor(config) {
          super(config);
          window.connection = this;
        }
      };
      const capture = navigator.mediaDevices.getUserMedia.bind(
        navigator.mediaDevices,
      );
      navigator.mediaDevices.getUserMedia = async (options) => {
        if (window.deny) throw new DOMException("Denied", "NotAllowedError");
        const stream = await capture(options);
        window.opened.push(...stream.getTracks());
        return stream;
      };
    });
    page.on("pageerror", (e) => console.error(e.message));
    await page.route("https://offline.invalid/**", (route) => route.abort());
    await page.goto(origin + "/pwa/index.html");
    await page.locator("#recent").click();
    await page.locator("#audio-call").click();
  }
  await a.locator("#voice-start").click();
  await a.getByText(/Couldn’t connect/).waitFor();
  for (const page of pages)
    assert.equal(await page.evaluate(() => window.opened.length), 0);
  for (const page of pages) {
    await page.evaluate(() => {
      window.deny = true;
    });
    await page.locator("#voice-check").click();
    await page
      .locator("#voice-state")
      .filter({ hasText: "Allow the microphone in site or system settings, then test again." })
      .waitFor();
    assert.equal(await page.evaluate(() => window.opened.length), 0);
    await page.evaluate(() => {
      window.deny = false;
    });
    await page
      .context()
      .grantPermissions([...localPermissions, "microphone"], { origin });
    assert.equal(await page.locator("#voice-state").getAttribute("data-access"), "blocked");
    await page.locator("#voice-check").click();
    await page.getByText(/Microphone available/).waitFor();
    assert.equal(await page.locator("#voice-state").getAttribute("data-access"), "ready");
    assert.deepEqual(
      await page.evaluate(() => window.opened.map((t) => t.readyState)),
      ["ended"],
    );
  }
  for (const page of pages) {
    assert.equal(await page.locator("#voice-transport").inputValue(), "direct");
    assert.ok((await page.locator("#voice-issuer").textContent()).includes(new URL(origin).host));
  }
  await a.locator("#voice-transport").selectOption("relay");
  if (relayTest) {
    if (!nat) assert.equal(relay.exitCode, null);
    await b.locator("#voice-transport").selectOption("relay");
    await a.evaluate(() => {
      const read = Response.prototype.json;
      Response.prototype.json = async function () {
        const value = await read.call(this);
        if (value?.servers) {
          value.signature = "00".repeat(64);
          window.badIssuer = true;
          Response.prototype.json = read;
        }
        return value;
      };
    });
  }
  await a.locator("#voice-start").click();
  await a.getByText(/Relay access unavailable/).waitFor();
  if (relayTest) assert.equal(await a.evaluate(() => window.badIssuer), true);
  else await a.locator("#voice-transport").selectOption("direct");
  assert.equal(await a.evaluate(() => window.opened.length), 1);
  await b.locator("#voice-wait").click();
  await b.getByText(/Waiting for the other device/).waitFor();
  // Even a successful office reply cannot replace the waiting device's signature.
  await a.evaluate(() => {
    const read = Response.prototype.json;
    Response.prototype.json = async function () {
      const value = await read.call(this);
      if (value?.invitation) {
        value.invitation.signature = "00".repeat(64);
        window.tampered = true;
        Response.prototype.json = read;
      }
      return value;
    };
  });
  await a.locator("#voice-start").click();
  await a.getByText(/Couldn’t connect/).waitFor();
  assert.equal(await a.evaluate(() => window.tampered), true);
  assert.equal(await a.evaluate(() => window.opened.length), 1);
  await a.locator("#voice-start").click();
  for (const page of pages) {
    await page.getByText(/Connected · Microphone on/).waitFor({ timeout: 22000 });
    assert.deepEqual(
      await page.evaluate(() => window.opened.map((t) => t.readyState)),
      ["ended", "live"],
    );
    await page.waitForFunction(async () => {
      const stats = await window.connection.getStats();
      const audio = [...stats.values()].find(
        (x) => x.type === "inbound-rtp" && x.kind === "audio",
      );
      if (!audio?.totalAudioEnergy) return false;
      window.first ??= audio.totalSamplesReceived;
      return audio.totalSamplesReceived > window.first;
    });
  }
  if (relayTest) {
    // A peer-reflexive candidate describes how ICE learned the address.
    // Verify both ends of the selected transport, including the actual TURN
    // allocation, before accepting that label. Never print endpoint values.
    const pairs = await Promise.all(pages.map(page =>
      page.evaluate(async () => {
        const stats = await window.connection.getStats();
        const transport = [...stats.values()].find((row) => row.selectedCandidatePairId);
        const pair = stats.get(transport.selectedCandidatePairId);
        const endpoint = id => {
          const { candidateType, address, port, protocol } = stats.get(id);
          return { type: candidateType, address, port, protocol };
        };
        return {
          policy: window.connection.getConfiguration().iceTransportPolicy,
          local: endpoint(pair.localCandidateId),
          remote: endpoint(pair.remoteCandidateId),
        };
      })
    ));
    assert.equal(pairs.length, 2);
    for (const [i, { policy, local, remote }] of pairs.entries()) {
      assert.equal(policy, "relay");
      assert.equal(local.type, "relay");
      assert.ok(remote.type === "relay" || remote.type === "prflx");
      const other = pairs[1 - i].local;
      assert.ok(remote.address && remote.address === other.address &&
        remote.port > 0 && remote.port === other.port &&
        remote.protocol && remote.protocol === other.protocol,
        "Remote ICE endpoint did not match the peer's selected relay");
    }
    nat?.check(true);
    console.log("Verified relay-only selected ICE pairs and advancing audio on both phones.");
  }
  await a.locator("#voice-end").click();
  await b.getByText("Call ended.").waitFor();
  for (const page of pages)
    assert.deepEqual(
      await page.evaluate(() => window.opened.map((t) => t.readyState)),
      ["ended", "ended"],
    );
  if (relayTest) {
    if (nat) nat.block(true);
    else await stopRelay();
    await a.locator("#audio-call").click();
    await a.locator("#voice-transport").selectOption("relay");
    await b.locator("#voice-wait").click();
    await b.getByText(/Waiting for the other device/).waitFor();
    await a.locator("#voice-start").click();
    await a.getByText(/Couldn’t connect|Call timed out/).waitFor({timeout: 23000});
    await b.getByText(/Couldn’t connect|Call timed out/).waitFor({timeout: 23000});
    for (const page of pages) {
      assert.deepEqual(await page.evaluate(() => window.opened.map((t) => t.readyState)), ["ended", "ended"]);
      assert.equal(await page.evaluate(() => window.connection.signalingState), "closed");
    }
    await a.locator("#voice-end").click();
    nat?.block(false);
    await b.locator("#voice-transport").selectOption("all");
    console.log("Blocked TURN closed both connections without starting a microphone.");
  }
  // Repeat with the roles reversed. Hold the browser permission result
  // past loss of the foreground socket. No late stream may be published.
  await a.locator("#audio-call").click();
  assert.equal(await a.locator("#voice-transport").inputValue(), "direct");
  if (relayTest) await a.locator("#voice-transport").selectOption("all");
  await a.locator("#voice-wait").click();
  await a.getByText(/Waiting for the other device/).waitFor();
  await a.evaluate(() => {
    const capture = navigator.mediaDevices.getUserMedia;
    navigator.mediaDevices.getUserMedia = async (options) => {
      const stream = await capture(options);
      return new Promise((resolve) => {
        window.grant = () => resolve(stream);
      });
    };
  });
  await b.locator("#voice-start").click();
  await a.waitForFunction(() => !!window.grant);
  if (relayTest) {
    for (const page of pages)
      assert.equal(await page.evaluate(async () => {
        const stats = await window.connection.getStats();
        const transport = [...stats.values()].find((row) => row.selectedCandidatePairId);
        const pair = stats.get(transport.selectedCandidatePairId);
        return stats.get(pair.localCandidateId).candidateType;
      }), nat ? "relay" : "host");
    console.log(nat
      ? "Mixed mode recovered through the restored relay across both NATs."
      : "Mixed mode used direct audio transport while TURN was offline.");
  }
  await a.context().setOffline(true);
  await a.locator("#voice-session").waitFor({ state: "hidden" });
  await a.evaluate(() => window.grant());
  await a.waitForFunction(() =>
    window.opened.every((track) => track.readyState === "ended"),
  );
  assert.equal(
    await a.evaluate(() => document.querySelector("#voice-output").srcObject),
    null,
  );
  await b.getByText("Call ended.").waitFor();
  assert.equal(
    await b.evaluate(() =>
      window.opened.every((track) => track.readyState === "ended"),
    ),
    true,
  );
  assert.equal(endpoint.deposits, 0);
  console.log(
    "Two signed-in PWA pages negotiated audio with reciprocal consent and released both microphones on hangup.",
  );
  console.log(
    "Two foreground WSS sessions negotiated WebRTC. Both received advancing non-silent audio. No custody deposits.",
  );
} finally {
  await stopRelay();
  await Promise.allSettled(browsers.map(browser => browser.close()));
  for (const socket of sockets) socket.destroy();
  server?.close();
  if (native && native.exitCode === null) {
    native.kill();
    await exited;
  }
  try {
    await worker?.dispose();
  } finally {
    try {
      nat?.close();
    } finally {
      await rm(root, { recursive: true, force: true });
    }
  }
}
