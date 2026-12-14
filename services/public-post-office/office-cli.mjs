// Run on a host with HTTPS access to both post offices. The bridge has a
// scoped transport credential and never receives mailbox decryption keys.
import { readFile, open, rename } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { mailRequest } from "../../site/pwa/office.js";
import { hex, unhex } from "../../site/pwa/wire.js";
import { verifyEnvelope } from "../../site/pwa/envelope.js";

const args = process.argv.slice(2);
const json = async (file) => JSON.parse(await readFile(file, "utf8"));
async function write(file, value) {
  const out = await open(file, "wx", 0o600);
  try {
    await out.writeFile(JSON.stringify(value) + "\n");
    await out.sync();
  } finally {
    await out.close();
  }
}
async function generateKey(file) {
  const pair = await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ]);
  const publicKey = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)),
  );
  const pkcs8 = hex(
    new Uint8Array(await crypto.subtle.exportKey("pkcs8", pair.privateKey)),
  );
  await write(file, { publicKey, pkcs8 });
  console.log(publicKey);
}
async function bridge(path) {
  const config = await json(path);
  const localPath = (name) => resolve(dirname(path), name);
  const credentials = await json(localPath(config.keyFile));
  const key = await crypto.subtle.importKey(
    "pkcs8",
    unhex(credentials.pkcs8, credentials.pkcs8.length / 2),
    "Ed25519",
    false,
    ["sign"],
  );
  const publicKey = await crypto.subtle.importKey(
    "raw",
    unhex(credentials.publicKey, 32),
    "Ed25519",
    true,
    ["verify"],
  );
  const device = { signing: { privateKey: key, publicKey } };
  const { account, mailbox, local, remote } = config;
  unhex(account, 32);
  unhex(mailbox, 32);
  if (!mailbox.startsWith("4d544633") || local.key === remote.key)
    throw Error("Expected one federated mailbox and two distinct offices");
  const statePath = localPath(config.cursorFile);
  const scope = JSON.stringify([account, mailbox, local.key, remote.key]);
  let state = { scope, outbound: 0, inbound: 0 };
  try {
    state = await json(statePath);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  if (state.scope !== scope)
    throw Error("Cursor belongs to another mailbox or office");
  for (const [direction, source, target] of [
    ["outbound", local, remote],
    ["inbound", remote, local],
  ]) {
    for (let n = 0; n < 32; n++) {
      const { items } = await mailRequest(
        source,
        device,
        account,
        mailbox,
        "read",
        state[direction],
      );
      if (!items.length) break;
      const item = items[0];
      if (
        typeof item.event !== "string" ||
        item.event.length > 128 * 1024 ||
        !Number.isSafeInteger(item.cursor) ||
        item.cursor <= state[direction]
      )
        throw Error("Invalid mailbox page");
      const wire = unhex(item.event, item.event.length / 2);
      if (
        item.id !== hex(wire.subarray(0, 32)) ||
        !(await verifyEnvelope(wire, mailbox))
      )
        throw Error("Invalid opaque envelope");
      await mailRequest(target, device, account, mailbox, "deposit", wire);
      state[direction] = item.cursor;
      const temp = statePath + "." + randomUUID();
      await write(temp, state);
      await rename(temp, statePath);
    }
  }
  if (config.presence === true) {
    try {
      const { packet } = await mailRequest(
        remote,
        device,
        account,
        mailbox,
        "presence-bridge",
        "{}",
      );
      if (packet) {
        const result = await mailRequest(
          local,
          device,
          account,
          mailbox,
          "presence",
          packet,
        );
        await mailRequest(
          remote,
          device,
          account,
          mailbox,
          "presence-bridge",
          JSON.stringify({ lease: packet, result }),
        );
      }
    } catch {
      // The next scheduled round can renew presence. Never report the
      // committed mailbox cursors as a failed transfer or log a lease.
      process.stderr.write("Mail synced. Presence refresh unavailable.\n");
    }
  }
}
if (args.length !== 2 || !["keygen", "bridge"].includes(args[0]))
  throw Error(
    "Usage: node office-cli.mjs keygen KEY_FILE | bridge CONFIG_FILE",
  );
if (args[0] === "keygen") await generateKey(args[1]);
else await bridge(resolve(args[1]));
