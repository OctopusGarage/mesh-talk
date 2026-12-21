// Explicit operator check. No account private key, real conversations or
// persistent device keys are needed. Only use a dedicated development account.
import { execFile, spawn } from "node:child_process";
import { setTimeout as delay } from "node:timers/promises";
import { once } from "node:events";
import { promisify } from "node:util";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import assert from "node:assert/strict";
import { readFile, writeFile } from "node:fs/promises";
import { ConnectionProblem } from "../../packages/web-protocol/http.js";
import { checkOffice, mailRequest } from "../../packages/web-protocol/office-request.js";
import {
  federatedMailbox,
  openMail,
  wrapMail,
} from "../../packages/web-protocol/mailbox.js";
import { hex, unhex } from "../../packages/web-protocol/wire.js";

// Anonymous preflights never create a grant or touch a mailbox.
export async function checkBrowserOrigin(site, host, request = fetch) {
  const { origin, protocol } = new URL(site);
  assert.equal(protocol, "https:");
  const url = new URL("/v1/identity", host);
  assert.equal(url.protocol, "https:");
  const probe = (source) =>
    request(url, {
      method: "OPTIONS",
      redirect: "error",
      signal: AbortSignal.timeout(10000),
      headers: {
        Origin: source,
        "Access-Control-Request-Method": "POST",
        "Access-Control-Request-Headers": "Content-Type",
      },
    });
  const allowed = await probe(origin);
  assert.equal(allowed.status, 204, host);
  assert.equal(allowed.headers.get("Access-Control-Allow-Origin"), origin, host);
  assert.equal(allowed.headers.get("Access-Control-Allow-Methods"), "POST", host);
  assert.equal(allowed.headers.get("Access-Control-Allow-Headers")?.toLowerCase(), "content-type", host);
  const denied = await probe(origin + ".invalid");
  assert.equal(denied.status, 403, host);
  assert.equal(denied.headers.has("Access-Control-Allow-Origin"), false, host);
}

// Repeat only a lost transport observation. A readable HTTP error, bad
// signature or unexpected successful read must still fail the assertion.
async function observe(read) {
  for (let attempt = 0; ; attempt++) {
    try {
      return await read();
    } catch (error) {
      if (
        !(error instanceof ConnectionProblem) ||
        error.status !== 0 ||
        attempt >= 2
      )
        throw error;
      await delay(500 * 2 ** attempt);
    }
  }
}
export async function prepareLive(url, file) {
  const { listen } = await import("../../scripts/validation/pwa-bridge-fixture.mjs");
  const config = JSON.parse(await readFile(file, "utf8"));
  const office = { url, key: config.office };
  const account = config.account.pub;
  unhex(account, 32);
  await observe(() => checkOffice(office));
  const raw = async (pair) =>
    new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  async function endpoint() {
    const signing = await crypto.subtle.generateKey("Ed25519", true, [
      "sign",
      "verify",
    ]);
    const exchange = await crypto.subtle.generateKey("X25519", false, [
      "deriveBits",
    ]);
    return {
      signing,
      exchange,
      public: {
        ed25519_pub: await raw(signing),
        x25519_pub: await raw(exchange),
      },
    };
  }
  const [left, right] = await Promise.all([endpoint(), endpoint()]);
  const [a, b] = await Promise.all([
    federatedMailbox(left, right),
    federatedMailbox(right, left),
  ]);
  const mailbox = hex(a.id);
  assert.equal(mailbox, hex(b.id));
  const request = (device, action, value) => {
    const submit = () =>
      mailRequest(office, device, account, mailbox, action, value);
    return action === "read" ? observe(submit) : submit();
  };
  const denied = (error) => error.status === 403;
  async function admin(action, peer) {
    const device = hex(peer.public.ed25519_pub);
    const response = await fetch(url + "/v1/" + action, {
      method: "POST",
      redirect: "error",
      headers: {
        "Content-Type": "application/json",
        Authorization: "Bearer " + config.operator,
      },
      body: JSON.stringify(
        action === "grant"
          ? { account, device, mailbox, role: "bridge" }
          : { account, device },
      ),
      signal: AbortSignal.timeout(15000),
    });
    assert.equal(response.status, 200, action);
  }
  const grant = (peer) => ({
    account,
    device: hex(peer.public.ed25519_pub),
    mailbox,
    role: "bridge",
  });
  return {
    grant: grant(right),
    async check(native) {
      await assert.rejects(request(left, "read", 0), denied);
      let ended;
      try {
        await admin("grant", left);
        const payloads = Array.from({ length: 3 }, () =>
          crypto.getRandomValues(new Uint8Array(64)),
        );
        let cursor = 0;
        for (const data of payloads) {
          const wire = await wrapMail(a, data);
          const receipt = await request(left, "deposit", wire);
          assert.ok(receipt.cursor > cursor);
          cursor = receipt.cursor;
          assert.equal((await request(left, "deposit", wire)).cursor, cursor);
        }
        await admin("grant", right);
        if (native) {
          const { dir, cli, local, cert } = native;
          const bridge = join(dir, "live-bridge.json");
          await writeFile(
            join(dir, "live-key"),
            JSON.stringify({
              publicKey: grant(right).device,
              pkcs8: hex(
                new Uint8Array(
                  await crypto.subtle.exportKey(
                    "pkcs8",
                    right.signing.privateKey,
                  ),
                ),
              ),
            }),
            { mode: 0o600, flag: "wx" },
          );
          await writeFile(
            bridge,
            JSON.stringify({
              account,
              mailbox,
              keyFile: "live-key",
              cursorFile: "live-cursor.json",
              local,
              remote: office,
            }),
          );

          const round = () =>
            promisify(execFile)(process.execPath, [cli, "bridge", bridge], {
              timeout: 90000,
              env: { ...process.env, NODE_EXTRA_CA_CERTS: cert },
            });
          await round();
          const progress = JSON.parse(
            await readFile(join(dir, "live-cursor.json"), "utf8"),
          );
          assert.equal(progress.inbound, cursor);
          assert.equal(progress.outbound, 0);
          await round();
          const replay = JSON.parse(
            await readFile(join(dir, "live-cursor.json"), "utf8"),
          );
          assert.ok(replay.outbound > 0);
          assert.equal(replay.inbound, cursor);
          console.log(
            "Passed real public to native custody and deduplicated reverse bridge replay.",
          );
        }
        let after = 0;
        for (const data of payloads) {
          const { items } = await request(right, "read", after);
          const item = items[0];
          assert.ok(item.cursor > after);
          assert.deepEqual(
            await openMail(b, unhex(item.event, item.event.length / 2)),
            data,
          );
          after = item.cursor;
        }
        assert.equal(after, cursor);
        assert.deepEqual((await request(right, "read", after)).items, []);
        const initial = Promise.withResolvers();
        let notice = Promise.withResolvers();
        let opened = false;
        ended = listen(
          office,
          left,
          account,
          mailbox,
          () => {
            if (opened) notice.resolve();
            else {
              opened = true;
              initial.resolve();
            }
          },
          () => {},
        ).catch((error) => {
          initial.reject(error);
          return error;
        });
        await initial.promise;
        const timings = [];
        const rounds = process.env.PWA_MEASURE_OFFICE === "1" ? 20 : 1;
        for (let index = 0; index < rounds; index++) {
          notice = Promise.withResolvers();
          const reply = crypto.getRandomValues(new Uint8Array(64));
          const start = performance.now();
          const wake = notice.promise.then(() => performance.now() - start);
          const receipt = await request(right, "deposit", await wrapMail(b, reply));
          const custody = performance.now() - start;
          const notified = await Promise.race([
            wake,
            new Promise((_, reject) =>
              setTimeout(() => reject(Error("Missing mail wake")), 10000).unref(),
            ),
          ]);
          const { items } = await request(left, "read", after);
          assert.equal(items.length, 1);
          assert.equal(items[0].cursor, receipt.cursor);
          assert.deepEqual(
            await openMail(a, unhex(items[0].event, items[0].event.length / 2)),
            reply,
          );
          after = receipt.cursor;
          timings.push({ custody, notified, opened: performance.now() - start });
        }
        if (rounds > 1) {
          const p95 = (key) => Math.round(timings.map(t => t[key]).sort((a,b) => a-b)[Math.ceil(rounds * 0.95)-1]);
          console.log("Public office P95 ms", { rounds, custody: p95("custody"), wake: p95("notified"), decrypted: p95("opened") });
        }
        console.log("Passed signed bridge wake on a new remote deposit.");
        if (native) {
          const { dir, cli, local, cert } = native;
          const child = spawn(
            process.execPath,
            [cli, "watch", join(dir, "live-bridge.json")],
            {
              env: { ...process.env, NODE_EXTRA_CA_CERTS: cert },
              stdio: "ignore",
            },
          );
          const exit = once(child, "exit");
          async function progress(predicate) {
            for (let n = 0; n < 180; n++) {
              assert.equal(child.exitCode, null, "Watch stopped early");
              const state = JSON.parse(
                await readFile(join(dir, "live-cursor.json"), "utf8"),
              );
              if (predicate(state)) return state;
              await delay(250);
            }
            throw Error("Bridge failed to advance");
          }
          try {
            const start = await progress((s) => s.inbound === after);
            // Wait for the local echo of the initial inbound transfer to settle.
            await progress((s) => s.outbound > start.outbound);
            // Trust the fixture CA in the isolated sender only.
            const { stdout } = await promisify(execFile)(
              process.execPath,
              [
                "--input-type=module",
                "-e",
                `
              import {bridgeSettings} from "../../scripts/validation/pwa-bridge-fixture.mjs";
              import {mailRequest} from "../../packages/web-protocol/office-request.js";
              const {config:{local,account,mailbox},device}=await bridgeSettings(process.argv[1]);
              const result=await mailRequest(local,device,account,mailbox,"deposit",Buffer.from(process.argv[2],"hex"));
              console.log(result.cursor);
            `,
                join(dir, "live-bridge.json"),
                hex(
                  await wrapMail(b, crypto.getRandomValues(new Uint8Array(64))),
                ),
              ],
              {
                cwd: new URL(".", import.meta.url),
                env: { ...process.env, NODE_EXTRA_CA_CERTS: cert },
                timeout: 30000,
              },
            );
            await progress((s) => s.outbound >= Number(stdout));
            const inbound = await request(
              left,
              "deposit",
              await wrapMail(a, crypto.getRandomValues(new Uint8Array(64))),
            );
            await progress((s) => s.inbound === inbound.cursor);
            console.log(
              "Passed continuous bridge recovery and both local and remote wakes.",
            );
          } finally {
            child.kill();
            await exit;
          }
        }
      } finally {
        await Promise.all([admin("revoke", left), admin("revoke", right)]);
      }
      await assert.rejects(request(left, "read", 0), denied);
      if (ended) assert.equal((await ended)?.status, 403);
      await assert.rejects(request(right, "read", 0), denied);
      console.log(
        "Passed live office identity, scoped access, offline backlog, retries, incremental recovery, reply and revocation.",
      );
    },
  };
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  if (process.argv[2] === "--check-origin") {
    const { hostedOffice, hostedHomes } = await import(pathToFileURL(process.argv[4]).href);
    const office = hostedOffice(process.argv[3]);
    assert.ok(office, "Missing hosted office");
    for (const home of hostedHomes) {
      assert.deepEqual(hostedOffice(home), office);
      await checkBrowserOrigin(home, office.url);
    }
    await observe(() => checkOffice(office));
    console.log("Verified production office identity and both exact PWA origins.");
  } else {
    const live = await prepareLive(...process.argv.slice(2));
    await live.check();
  }
}
