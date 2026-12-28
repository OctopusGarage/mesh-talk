// Real browser adapter, device signatures, account grants and storage hosts.
// No desktop, bridge, active conversation or user profile participates.
import assert from "node:assert/strict";
import { generateKeyPairSync, randomUUID, createHash } from "node:crypto";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { createServer } from "node:http";
import { join } from "node:path";
import { writeFile } from "node:fs/promises";
import { officeModules, startOfficeRuntime } from "./pwa-office-fixture.mjs";

export async function verifyIndependentAvailability(page, dir) {
  const { publicKey, privateKey } = generateKeyPairSync("ed25519");
  const key = publicKey
    .export({ format: "der", type: "spki" })
    .subarray(-32)
    .toString("hex");
  const admin = "Bearer " + randomUUID();
  const roots = await page.evaluate(async () => {
    const { hex, utf8, join, fingerprint } = await import("./wire.js");
    const { availabilityChecks } = await import("./envelope.js");
    const { availabilityTurn } = await import("./availability.js");
    const checks = await availabilityChecks();
    const raw = async (keys) =>
      new Uint8Array(await crypto.subtle.exportKey("raw", keys.publicKey));
    const sign = async (keys, value) =>
      new Uint8Array(
        await crypto.subtle.sign("Ed25519", keys.privateKey, value),
      );
    const pair = () =>
      crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
    const a = await pair(),
      b = await pair();
    const through = Math.floor(Date.now() / 1000) + 300;
    async function phone(root, peer) {
      const signing = await pair(),
        device = await raw(signing),
        account = await raw(root);
      const certificate = {
        account_ed25519_pub: [...account],
        device_ed25519_pub: [...device],
        signature: [
          ...(await sign(
            root,
            join(utf8("mesh-talk-device-cert-v1"), account, device),
          )),
        ],
      };
      const target = await raw(peer);
      const tag = checks.reference(hex(account), hex(target), BigInt(through));
      const id = await fingerprint("mesh-talk-account-v1", target);
      const proof = hex(
        await sign(
          root,
          utf8(
            [
              "mesh-talk-availability-grant-v1",
              hex(account),
              hex(device),
              1,
              through,
              tag,
              "ps",
            ].join("\n"),
          ),
        ),
      );
      return {
        signing,
        certificate,
        id,
        permission: { generation: "1", through, tag, proof },
      };
    }
    const phones = await Promise.all([phone(a, b), phone(a, b), phone(b, a)]);
    window.testAvailability = async (key, index, mode) => {
      const phone = phones[index],
        accepted = [];
      const permission = { ...phone.permission };
      if (mode === "forged") permission.proof = "00".repeat(64);
      const original = window.fetch;
      let packets = 0,
        bytes = 0;
      window.fetch = async (url, init) => {
        if (url.origin !== "https://presence.invalid")
          return original(url, init);
        const request = JSON.parse(init.body);
        if (request.packet) {
          packets++;
          bytes += init.body.length;
        }
        const result = await window.officeAvailability(url.pathname, init.body);
        if (mode === "legacy" && url.pathname === "/v1/challenge")
          delete result.body.availability;
        if (mode === "tamper" && result.body.proofs?.length)
          result.body.proofs[0].signature = "00".repeat(64);
        return Response.json(result.body, { status: result.status });
      };
      try {
        await availabilityTurn(
          [{ url: "https://presence.invalid", key, presence: true }],
          { certificate: phone.certificate },
          phone,
          "4d544633" + "ac".repeat(28),
          new Map([[phone.id, permission]]),
          () => {},
          (id, expires) =>
            accepted.push(id === phone.id && expires > Date.now()),
        );
        return { accepted, packets, bytes };
      } finally {
        window.fetch = original;
      }
    };
    return phones.map((p) => ({
      account: hex(p.certificate.account_ed25519_pub),
      device: hex(p.certificate.device_ed25519_pub),
    }));
  });
  const accounts = [roots[0].account, roots[2].account];
  const source = await officeModules();
  const launch = () =>
    startOfficeRuntime({
      source,
      resourcePersistencePath: join(dir, "independent-presence"),
      bindings: {
        ACCOUNT_KEYS: accounts.join(","),
        PWA_ORIGIN: "https://presence.invalid",
        NODE_SIGNING_PKCS8: privateKey
          .export({ format: "der", type: "pkcs8" })
          .toString("hex"),
        ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
      },
    });
  let runtime = launch(),
    base;
  const dispatch = async (path, body, manage = false) => {
    const options = {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(manage ? { Authorization: admin } : {}),
      },
      body,
    };
    const result = base
      ? await fetch(base + path, options)
      : await runtime.dispatchFetch("https://office.test" + path, options);
    return {
      status: result.status,
      body: await result.json().catch(() => ({})),
    };
  };
  await page.exposeFunction("officeAvailability", (path, body) =>
    dispatch(path, body),
  );
  const turn = (key, i, mode) =>
    page.evaluate(
      ([key, i, mode]) => window.testAvailability(key, i, mode),
      [key, i, mode],
    );
  async function verify(key) {
    const initial = await turn(key, 0);
    assert.deepEqual(initial.accepted, []);
    assert.equal(initial.packets, 1);
    assert.deepEqual((await turn(key, 2)).accepted, [true]);
    assert.deepEqual((await turn(key, 1)).accepted, [true]);
    assert.deepEqual((await turn(key, 0, "forged")).packets, 0);
    assert.deepEqual((await turn(key, 2, "tamper")).accepted, []);
    assert.deepEqual((await turn(key, 2)).accepted, [true]);
    console.log(
      "Independent foreground availability without a bridge, one audience, signed request bytes",
      initial.bytes,
    );
  }
  try {
    for (const account of accounts)
      assert.equal(
        (
          await dispatch(
            "/v1/grant",
            JSON.stringify({ role: "account", account }),
            true,
          )
        ).status,
        200,
      );
    await verify(key);
    // Unexpired rows are intentionally lost across hibernation or restart.
    await runtime.dispose();
    runtime = launch();
    assert.deepEqual((await turn(key, 2)).accepted, []);
    assert.deepEqual((await turn(key, 0)).accepted, [true]);
    assert.deepEqual((await turn(key, 1)).accepted, [true]);
    for (let i = 0; i < 2; i++) {
      assert.equal(
        (await dispatch("/v1/revoke", JSON.stringify(roots[i]), true)).status,
        200,
      );
      assert.deepEqual((await turn(key, 2)).accepted, i === 0 ? [true] : []);
    }
    await runtime.dispose();
    runtime = launch();
    assert.deepEqual((await turn(key, 2)).accepted, []);
    assert.equal((await turn(key, 2, "legacy")).packets, 0);
    if (process.env.PWA_TEST_NATIVE_OFFICE !== "1") return;
    const grants = join(dir, "availability.json");
    await writeFile(
      grants,
      JSON.stringify(accounts.map((account) => ({ role: "account", account }))),
    );
    for (const profile of ["lan", "public"]) {
      const port = createServer().listen(0, "127.0.0.1");
      await once(port, "listening");
      const http = port.address().port;
      await new Promise((resolve) => port.close(resolve));
      const child = spawn(
        process.env.MESH_TALK_NODE || "target/debug/mesh-talk-node",
        [
          "--name",
          "Availability",
          "--keystore",
          join(dir, "availability-" + profile, "device"),
          "--password",
          "temporary",
          "--post-office",
          "--port",
          "0",
          "--discovery-port",
          "0",
          "--office-http-port",
          String(http),
          "--office-http-grants",
          grants,
          "--pwa-origin",
          "https://presence.invalid",
          ...(profile === "public" ? ["--office-http-public"] : []),
        ],
        { stdio: ["ignore", "ignore", "inherit"] },
      );
      const exit = once(child, "exit");
      try {
        base = "http://127.0.0.1:" + http;
        let identity;
        for (let i = 0; i < 100 && child.exitCode === null; i++) {
          try {
            identity = await dispatch(
              "/v1/identity",
              JSON.stringify({ client: "aa".repeat(32) }),
            );
            break;
          } catch {
            await new Promise((resolve) => setTimeout(resolve, 100));
          }
        }
        assert.ok(
          identity?.body.publicKey,
          profile + " availability host unavailable",
        );
        await verify(identity.body.publicKey);
      } finally {
        child.kill();
        await exit;
      }
    }
  } finally {
    await runtime.dispose();
    await page.evaluate(() => delete window.testAvailability);
  }
}
