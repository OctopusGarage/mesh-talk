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
    const { hex, utf8, join, fingerprint, createExchangePair } =
      await import("./wire.js");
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
    async function phone(root, peer, installed) {
      const signing = installed?.signing ?? (await pair()),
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
        exchange: installed?.exchange ?? (await createExchangePair()),
        certificate,
        id,
        permission: { generation: "1", through, tag, proof },
      };
    }
    const installed = await (await import("./device.js")).loadDevice();
    const phones = await Promise.all([
      phone(a, b),
      phone(a, b, installed),
      phone(b, a),
    ]);
    const { exchangeNotes, syncNotes, recordNote } =
      await import("./contact-notes.js");
    const { mailRequest } = await import("./office-request.js");
    const deviceKey = (p) => hex(p.certificate.device_ed25519_pub);
    const owner = hex(await raw(a));
    const participant = async (p) =>
      [deviceKey(p), hex(await raw(p.exchange)), 1].join("\n");
    const scope = [
      "mesh-talk-contact-notes-v1",
      owner,
      await participant(phones[0]),
      await participant(phones[1]),
    ].join("\n");
    const slot =
      "4d544633" +
      hex(
        new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(scope))),
      ).slice(0, 56);
    const permit = scope + "\n" + through;
    const signature = hex(await sign(a, utf8(permit)));
    const grant = [slot, permit, signature];
    const reverse = [
      "mesh-talk-contact-notes-v1",
      owner,
      await participant(phones[1]),
      await participant(phones[0]),
    ].join("\n");
    const replyPermit = reverse + "\n" + through;
    const reply = [
      "4d544633" +
        hex(
          new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(reverse))),
        ).slice(0, 56),
      replyPermit,
      hex(await sign(a, utf8(replyPermit))),
    ];
    window.testNotes = async (key, mode) => {
      const office = { url: "https://presence.invalid", key };
      const original = window.fetch;
      const nickname = "Private-Sibling-备注";
      const journal = {
        revision: 1,
        rows: [
          {
            account: phones[0].id,
            base: "",
            value: nickname,
            seq: 1,
            seen: {},
          },
        ],
      };
      let calls = 0,
        status,
        exposed = false;
      window.fetch = async (url, init) => {
        if (url.origin !== "https://presence.invalid")
          return original(url, init);
        const packet = JSON.parse(init.body).packet;
        if (packet) {
          calls++;
          if (packet.includes(nickname) || packet.includes(phones[0].id))
            exposed = true;
        }
        const result = await window.officeAvailability(url.pathname, init.body);
        status = result.status;
        if (mode === "old") delete result.body.contactNotes;
        if (mode === "swap" && result.body.data) result.body.revision++;
        if (mode === "tamper" && result.body.data)
          result.body.data =
            result.body.data.slice(0, -1) +
            (result.body.data.endsWith("0") ? "1" : "0");
        return Response.json(result.body, { status });
      };
      let received;
      try {
        if (mode === "projection") {
          const binding = phones[1];
          const links = [grant, reply];
          const peer = { account: phones[0].id, remark: null };
          const noOp = () => {};
          const refresh = (nodes = [], contacts = [peer], direct = false) =>
            syncNotes(binding, links, nodes, contacts, direct, noOp);
          const committed = await recordNote(
            binding,
            links,
            peer,
            "Concurrent",
            noOp,
          );
          const [local] = await refresh();
          const [conflict] = await refresh([office]);
          const [restored] = await refresh();
          const resolved = await recordNote(
            binding,
            links,
            conflict,
            nickname,
            noOp,
          );
          const [chosen] = await refresh([office]);
          const before = calls;
          await refresh([office]);
          const noRepeatUpload = calls === before + 1;
          const removed = await refresh([], [], true);
          const [readded] = await refresh();
          return {
            committed,
            offline: local.remark,
            conflict: conflict.noteConflict?.sort(),
            restored: restored.noteConflict?.sort(),
            resolved,
            chosen: chosen.remark,
            noRepeatUpload,
            removed: removed.length,
            readded: readded.remark,
            exposed,
          };
        }
        if (mode === "foreign" || mode === "wrong" || mode === "forged") {
          const sender =
            phones[mode === "foreign" ? 2 : mode === "wrong" ? 0 : 1];
          await mailRequest(
            { ...office, notesOnly: true },
            sender,
            hex(sender.certificate.account_ed25519_pub),
            slot,
            "directory",
            JSON.stringify({
              revision: 0,
              notes: [permit, mode === "forged" ? "00".repeat(64) : signature],
            }),
          ).catch(() => {});
        } else {
          const sender = phones[mode === "write" ? 0 : 1];
          const version =
            mode === "write"
              ? journal
              : { revision: mode === "replay" ? 1 : 0, rows: [] };
          const row = await exchangeNotes(
            office,
            sender,
            sender,
            grant,
            version,
            () => {},
          ).catch(() => undefined);
          received = row?.rows[0]?.value === nickname;
        }
        return { received, exposed, calls, status };
      } finally {
        window.fetch = original;
      }
    };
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
  const origins = await page.evaluate(async () => {
    const { hostedHomes } = await import("./install.js");
    return hostedHomes.map((home) => new URL(home).origin);
  });
  assert.equal(new Set(origins).size, 2);
  const source = await officeModules();
  const launch = () =>
    startOfficeRuntime({
      source,
      resourcePersistencePath: join(dir, "independent-presence"),
      bindings: {
        ACCOUNT_KEYS: accounts.join(","),
        PWA_ORIGIN: origins.join(","),
        NODE_SIGNING_PKCS8: privateKey
          .export({ format: "der", type: "pkcs8" })
          .toString("hex"),
        ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
      },
    });
  let runtime = launch(),
    base;
  const dispatch = async (path, body, manage = false, origin) => {
    const options = {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        ...(origin ? { Origin: origin } : {}),
        ...(manage ? { Authorization: admin } : {}),
      },
      body,
    };
    const result = base
      ? await fetch(base + path, options)
      : await runtime.dispatchFetch("https://office.test" + path, options);
    return {
      status: result.status,
      allowed: result.headers.get("access-control-allow-origin"),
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
  const notes = (key, mode) =>
    page.evaluate(([key, mode]) => window.testNotes(key, mode), [key, mode]);
  async function verify(key) {
    const verifier = await crypto.subtle.importKey(
      "raw",
      Buffer.from(key, "hex"),
      "Ed25519",
      false,
      ["verify"],
    );
    for (const origin of [...origins, origins[0] + ".invalid"]) {
      const client = Buffer.from(
        crypto.getRandomValues(new Uint8Array(32)),
      ).toString("hex");
      const response = await dispatch(
        "/v1/identity",
        JSON.stringify({ client }),
        false,
        origin,
      );
      if (origins.includes(origin)) {
        assert.equal(response.status, 200);
        assert.equal(response.allowed, origin);
        assert.ok(
          await crypto.subtle.verify(
            "Ed25519",
            verifier,
            Buffer.from(response.body.signature, "hex"),
            Buffer.from("mesh-talk-public-office-identity-v1\n" + client),
          ),
        );
      } else {
        assert.equal(response.status, 403);
        assert.equal(response.allowed, null);
      }
    }
    console.log(
      "Verified both hosted PWA origins and exclusion of an unrelated origin",
    );
    const stored = await notes(key, "write");
    assert.equal(stored.exposed, false);
    assert.equal(stored.status, 200);
    assert.equal(stored.calls, 1);
    assert.equal((await notes(key, "read")).received, true);
    for (const mode of ["tamper", "swap", "replay"])
      assert.equal((await notes(key, mode)).received, false, mode);
    for (const mode of ["foreign", "wrong", "forged"])
      assert.equal((await notes(key, mode)).status, 403, mode);
    assert.equal((await notes(key, "old")).calls, 0);
    console.log(
      "Verified sealed sibling change, replay, tamper, outsider, direction and legacy refusal",
    );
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
    const alternatives = ["Concurrent", "Private-Sibling-备注"];
    assert.deepEqual(await notes(key, "projection"), {
      committed: true,
      offline: "Concurrent",
      conflict: alternatives,
      restored: alternatives,
      resolved: true,
      chosen: alternatives[1],
      noRepeatUpload: true,
      removed: 0,
      readded: null,
      exposed: false,
    });
    console.log(
      "Verified offline save, concurrent edits, conflict recovery, custody reuse and removal",
    );
    // Unexpired rows are intentionally lost across hibernation or restart.
    await runtime.dispose();
    runtime = launch();
    assert.deepEqual((await turn(key, 2)).accepted, []);
    assert.deepEqual((await turn(key, 0)).accepted, [true]);
    assert.deepEqual((await turn(key, 1)).accepted, [true]);
    assert.equal((await notes(key, "read")).received, true);
    for (let i = 0; i < 2; i++) {
      assert.equal(
        (await dispatch("/v1/revoke", JSON.stringify(roots[i]), true)).status,
        200,
      );
      assert.equal((await notes(key, "read")).status, 403);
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
          origins.join(","),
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
    await page.evaluate(() => {
      delete window.testAvailability;
      delete window.testNotes;
    });
  }
}
