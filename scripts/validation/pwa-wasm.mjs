// Check the published PWA bindings without opening a listening socket.
import { verifyOfficeSetup } from "./pwa-setup.mjs";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile, stat } from "node:fs/promises";
import { join } from "node:path";
import { chromium } from "../../frontend/node_modules/playwright/index.mjs";

const root = join(process.argv[2], "pwa");
const worker = await readFile(join(root, "sw.js"), "utf8");
const shell = JSON.parse(worker.match(/^const files = (.+);$/m)[1]);
// Use the real protocol bindings before deployment. The site discovery
// fixture intentionally uses small placeholders for the WASM artifacts.
let shellBytes = 0;
for (const file of Object.keys(shell))
  shellBytes += (await stat(join(root, file === "./" ? "index.html" : file))).size;
assert.ok(shellBytes <= 1024 * 1024, `Offline shell exceeded 1 MiB (${shellBytes} bytes)`);
console.log("Offline shell bytes", shellBytes);
const browser = await chromium.launch();
try {
  await verifyOfficeSetup(browser, process.argv[2]);
  const page = await browser.newPage();
  await page.route("**/*", async (route) => {
    const url = new URL(route.request().url());
    if (url.href === "https://fixture.invalid/")
      return route.fulfill({
        contentType: "text/html",
        body: "<!doctype html>",
      });
    // Serve the independent Node implementation only to this conformance test.
    if (url.href === "https://fixture.invalid/reference.js")
      return route.fulfill({
        contentType: "text/javascript",
        body: await readFile(new URL("../../packages/web-protocol/envelope.js", import.meta.url)),
      });
    const name = url.pathname.slice(1);
    if (
      url.host !== "fixture.invalid" ||
      !Object.hasOwn(shell, name) ||
      name.includes("/")
    )
      return route.abort();
    const body = await readFile(join(root, name));
    assert.equal(createHash("sha256").update(body).digest("hex"), shell[name]);
    await route.fulfill({
      contentType: name.endsWith(".wasm")
        ? "application/wasm"
        : "text/javascript",
      body,
    });
  });
  await page.goto("https://fixture.invalid/");
  await page.evaluate(async () => {
    const js = await import("./reference.js");
    const wasm = await import("./envelope.js");
    const reference = await js.ratchetProfile();
    const profile = await wasm.ratchetProfile();
    const pub = Uint8Array.from({ length: 32 }, (_, i) => i);
    const expected = reference.header(pub, 0x10203040, 0xfffffffe);
    const header = profile.header(pub, 0x10203040, 0xfffffffe);
    const counters = profile.counters(js.join(Uint8Array.of(1), expected).subarray(1));
    if (
      profile.maxGap !== reference.maxGap ||
      profile.maxSkipped !== reference.maxSkipped ||
      js.hex(header) !== js.hex(expected) ||
      counters[0] !== 0x10203040 || counters[1] !== 0xfffffffe ||
      profile.header(pub.slice(1), 0, 0) !== undefined ||
      profile.counters(header.slice(1)) !== undefined ||
      profile.counters(js.join(header, Uint8Array.of(0))) !== undefined
    ) throw Error("Ratchet header or receive limits differ from the wire profile");
    // Exercise the published Web Crypto adapter with the production binding.
    const { startRatchet, sealRatchet, openRatchet } = await import("./ratchet.js");
    const { createExchangePair } = await import("./wire.js");
    const [left, right] = await Promise.all([createExchangePair(), createExchangePair()]);
    const publicBytes = async (pair) => new Uint8Array(
      await crypto.subtle.exportKey("raw", pair.publicKey),
    );
    const sending = await startRatchet(left, await publicBytes(right), true);
    const receiving = await startRatchet(right, await publicBytes(left), false);
    const first = await sealRatchet(sending, Uint8Array.of(1));
    const second = await sealRatchet(first.state, Uint8Array.of(2));
    const later = await openRatchet(receiving, second.wire);
    const damaged = first.wire.slice();
    damaged[damaged.length - 1] ^= 1;
    let rejected = false;
    try {
      await openRatchet(later.state, damaged);
    } catch {
      rejected = true;
    }
    const earlier = await openRatchet(later.state, first.wire);
    if (!rejected || left.privateKey.extractable || right.privateKey.extractable ||
        later.plaintext[0] !== 2 || earlier.plaintext[0] !== 1 ||
        later.state.skipped.size !== 1 || earlier.state.skipped.size !== 0)
      throw Error("Browser ratchet failed out-of-order retry");
    const outbox = await wasm.outboxPolicy();
    const office = { key: "b" };
    const pinned = { route: "office", officeKey: "a" };
    const held = { ...pinned, custody: { office: "a" } };
    const routed = { ...pinned, officeSet: ["a", "b"] };
    const intent = { route: "desktop", fallbackKey: "a", alternates: ["b"] };
    if (
      !outbox.canSubmit(intent) ||
      !outbox.canSubmit(intent, office) ||
      outbox.canSubmit({ route: "desktop" }, office) ||
      outbox.canSubmit({ route: "office" }, office, true) ||
      outbox.canSubmit(pinned, office, true) ||
      !outbox.canSubmit(routed, office) ||
      outbox.canSubmit(routed, { key: "c" }) ||
      outbox.canSubmit({ ...routed, requiresRetry: true }, office) ||
      outbox.canSubmit({ ...routed, recoveryOffice: "a" }, office) ||
      outbox.canSubmit({ ...routed, ...held }, office) ||
      outbox.canSubmit({ ...routed, officeSet: ["b"] }, office) ||
      outbox.canSubmit({ ...routed, route: "office-set" }, office) ||
      outbox.canSubmit(held, office) ||
      !outbox.canSubmit(held, office, true) ||
      outbox.canSubmit({ ...held, officeKey: "c" }, office, true) ||
      outbox.retryAction(true, false, false, false, true) !== "Skip" ||
      outbox.retryAction(false, false, true, true, false) !== "StopRecovery" ||
      outbox.retryAction(false, false, true, false, false) !== "RequireRetry" ||
      outbox.retryAction(false, false, true, false, true) !== "Submit" ||
      outbox.recoveryPaused(true, 3) ||
      !outbox.recoveryPaused(true, 4) ||
      !outbox.recoveryPaused(false, 0)
    ) throw Error("Unexpected durable outbox decision");
    const keys = await crypto.subtle.generateKey("Ed25519", false, [
      "sign",
      "verify",
    ]);
    const author = new Uint8Array(
      await crypto.subtle.exportKey("raw", keys.publicKey),
    );
    const device = crypto.getRandomValues(new Uint8Array(32));
    const certificate = new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        keys.privateKey,
        js.join(js.text("mesh-talk-device-cert-v1"), author, device),
      ),
    );
    const changed = device.slice();
    changed[0] ^= 1;
    for (const verifier of [js, wasm]) {
      for (const [issuer, subject, proof, expected] of [
        [author, device, certificate, true],
        [author, changed, certificate, false],
        [author, device, new Uint8Array(64), false],
        [author.slice(1), device, certificate, false],
        [author, device.slice(1), certificate, false],
        [author, device, certificate.slice(1), false],
      ]) {
        if (
          (await verifier.verifyCertificate(issuer, subject, proof)) !==
          expected
        )
          throw Error("Unexpected device certificate verdict");
      }
    }
    for (const verifier of [js, wasm]) {
      const expiry = 1_900_000_000_123;
      if (
        !(await verifier.receiptIsLive(expiry - 1, expiry)) ||
        (await verifier.receiptIsLive(expiry, expiry))
      )
        throw Error("Invalid receipt expiry boundary");
      const half = { event: "ab".repeat(32768) };
      for (const [items, expected] of [
        [[half, half], true],
        [[half, half, { event: "00" }], false],
        [Array(8).fill({ event: "00" }), true],
        [Array(9).fill({ event: "00" }), false],
        [[{ event: "a" }], false],
        [[null], false],
      ]) {
        if ((await verifier.mailPageFits(items)) !== expected)
          throw Error("Invalid mailbox page budget");
      }
      const request = await verifier.officeRequestText(
        "read",
        "A",
        "D",
        "M",
        "N",
        "page-v1:42",
      );
      const receipt = await verifier.custodyText(
        "A",
        "M",
        "E",
        Number.MAX_SAFE_INTEGER,
        1900000000123,
      );
      if (
        request !==
          "mesh-talk-public-office-v1\nread\nA\nD\nM\nN\npage-v1:42" ||
        receipt !==
          "mesh-talk-public-office-custody-v1\nA\nM\nE\n9007199254740991\n1900000000123"
      )
        throw Error("Unexpected office signing input");
    }
    const max = Number.MAX_SAFE_INTEGER;
    for (const [cursor, expires, expected] of [
      [max, 1, true],
      [1, max, true],
      [0, 1, false],
      [1, -1, false],
      [max + 1, 1, false],
      [1, 1.5, false],
      ["1", 1, false],
    ]) {
      const input = js.custodyText("A", "M", "E", cursor, expires);
      const proof = new Uint8Array(
        await crypto.subtle.sign("Ed25519", keys.privateKey, js.text(input)),
      );
      for (const verifier of [js, wasm]) {
        const check = (box) =>
          verifier.verifyCustodySignature(
            author, proof, "A", box, "E", cursor, expires,
          );
        if ((await check("M")) !== expected || (await check("other")))
          throw Error("Unexpected signed custody verdict");
      }
    }
    // Use the actual installed sender, recipient and both verifier adapters.
    // A text and its automatic reply may occupy exactly the same size bucket.
    const { prepareText, readReply } = await import("./message.js");
    const { makeReceipt, openReceipt } = await import("./receipt.js");
    const { federatedMailbox, wrapMail, openMail } = await import("./mailbox.js");
    const alice = { signing: keys, exchange: left };
    const bob = {
      signing: await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]),
      exchange: right,
    };
    const peer = async ({ signing, exchange }, account) => ({
      account, public: { ed25519_pub: await publicBytes(signing), x25519_pub: await publicBytes(exchange) },
    });
    const a = await peer(alice, "11".repeat(16)), b = await peer(bob, "22".repeat(16));
    const out = await federatedMailbox(alice, b), back = await federatedMailbox(bob, a);
    const mailboxId = js.hex(out.id);
    let chain;
    const grant = "7a".repeat(16);
    for (const [logicalId, quiet] of [
      ["aa".repeat(32), false],
      [grant + "4d544731" + "ab".repeat(12), true],
      [grant + "4d544730" + "ab".repeat(12), false],
      [undefined, true],
    ]) {
      const session = await startRatchet(left, b.public.x25519_pub, true);
      const text = await prepareText(alice, b, session, a.account, "x".repeat(400), null,
        logicalId ? { logicalId, clock: Date.now() } : undefined);
      const message = await wrapMail(out, text.event);
      const incoming = await readReply(await openMail(back, message), bob, a, b.account,
        await startRatchet(right, a.public.x25519_pub, false), 1);
      const ack = await makeReceipt(bob, a, b.account, incoming, chain);
      chain = ack.next;
      const wire = await wrapMail(back, ack.event);
      const proof = await openReceipt(alice, b, a.account, await openMail(out, wire));
      if (proof?.eventId !== text.eventId || proof.logicalId !== text.logicalId ||
          message.length !== wire.length || message[112] !== 0 ||
          (wire[112] !== 0) !== quiet || js.hex(wire) !== js.hex(await wrapMail(back, ack.event)))
        throw Error("Receipt disposition, binding or retry identity changed");
      const changedFields = wire.slice(32, -72);
      changedFields.set(quiet ? js.u64(0) : js.quietHeader, 80);
      const relabelled = await js.signEvent(changedFields, back.signer);
      let refused = false;
      try { await openMail(out, relabelled); }
      catch (error) { refused = error.message === "Invalid mailbox disposition"; }
      if (!refused) throw Error("Opened a relabelled delivery control");
      for (const verifier of [js, wasm]) {
        if (!(await verifier.verifyEnvelope(wire, mailboxId))) throw Error("Receipt rejected");
        const forged = wire.slice();
        forged[112] ^= 1;
        if (await verifier.verifyEnvelope(forged, mailboxId)) throw Error("Forged purpose accepted");
      }
    }
    const mailbox = new Uint8Array(32);
    mailbox.set(js.text("MTF3"));
    for (const bucket of js.buckets) {
      const body = new Uint8Array(bucket + 28);
      const fields = js.join(
        mailbox,
        author,
        new Uint8Array(36),
        js.u64(body.length),
        body,
      );
      const wire = await js.signEvent(fields, keys.privateKey);
      async function check(data, expected, id = js.hex(mailbox)) {
        for (const verifier of [js, wasm]) {
          if ((await verifier.verifyEnvelope(data, id)) !== expected)
            throw Error("Unexpected envelope result at bucket " + bucket);
        }
      }
      await check(wire, true);
      if (bucket === js.buckets[0]) {
        const flags = fields.slice();
        flags.set(js.text("MTQ2"), 80);
        await check(await js.signEvent(flags, keys.privateKey), false);
        flags.set(js.text("MTQ1"), 80);
        flags.set(js.text("MTF3Shrt"));
        await check(await js.signEvent(flags, keys.privateKey), false, js.hex(flags.slice(0, 32)));
      }
      await check(wire, false, js.hex(mailbox).slice(0, -1) + "1");
      await check(wire.slice(1), false);
      await check(js.join(wire, new Uint8Array(1)), false);
      for (const offset of [0, 96, 104, 132, 140, wire.length - 1]) {
        const copy = wire.slice();
        copy[offset] ^= 1;
        await check(copy, false);
      }
    }
    if (
      !performance
        .getEntriesByType("resource")
        .some((e) => e.name.endsWith(".wasm"))
    )
      throw Error("No WASM request");
  });
} finally {
  await browser.close();
}
