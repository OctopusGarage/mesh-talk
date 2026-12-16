// Run on a host with HTTPS access to both post offices. The bridge has a
// scoped transport credential and never receives mailbox decryption keys.
import { readFile, open, rename, unlink } from "node:fs/promises";
import { dirname, resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { mailRequest, mailProof } from "../../site/pwa/office.js";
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
export async function bridgeSettings(path) {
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
  return { config, device, statePath: localPath(config.cursorFile) };
}
async function bridge(path, watch) {
  const { config, device, statePath } = await bridgeSettings(path);
  const { account, mailbox, local, remote } = config;
  // Bound sustained work below the 60 challenge/minute limit. A short burst
  // can drain immediately. Queue only operation admission, never network I/O.
  const admissions = [];
  remote.admit = async () => {
    for (;;) {
      const now = performance.now();
      while (admissions.length && admissions[0] <= now - 60000)
        admissions.shift();
      if (admissions.length < 54) {
        admissions.push(now);
        return;
      }
      await delay(admissions[0] + 60001 - now);
    }
  };
  const sources = [account, mailbox, local.key, remote.key];
  const gated = Object.hasOwn(config, "startOnPhone");
  if (gated) {
    if (!/^[a-f0-9]{64}$/.test(config.startOnPhone) || config.presence !== true)
      throw Error("Expected one phone signing key and presence forwarding");
    sources.push(config.startOnPhone);
  }
  const scope = JSON.stringify(sources);
  let state = { scope, outbound: 0, inbound: 0 };
  try {
    state = await json(statePath);
  } catch (error) {
    if (error.code !== "ENOENT") throw error;
  }
  if (
    state.scope !== scope ||
    ![state.inbound, state.outbound].every(
      (n) => Number.isSafeInteger(n) && n >= 0,
    )
  )
    throw Error("Cursor belongs to another mailbox or office");
  // A relay can readmit an older envelope under a later commit ordinal.
  // Only remember the bootstrap exclusions, never an ongoing message log.
  const limit = 105000; // native retention limit plus compaction slack
  if (
    state.excluded !== undefined &&
    (!Array.isArray(state.excluded) ||
      state.excluded.length > limit ||
      state.excluded.some(
        (id) => typeof id !== "string" || !/^[a-f0-9]{64}$/.test(id),
      ))
  )
    throw Error("Invalid bridge exclusions");
  const excluded = new Set(state.excluded);
  async function commit(next) {
    const temp = statePath + "." + randomUUID();
    try {
      await write(temp, next);
      await rename(temp, statePath);
      state = next;
    } catch (error) {
      if (error.code !== "EEXIST") await unlink(temp).catch(() => {});
      throw error;
    }
  }
  async function forwardPresence() {
    const { packet } = await mailRequest(
      remote,
      device,
      account,
      mailbox,
      "presence-bridge",
      "{}",
    );
    if (packet) {
      if (
        gated &&
        JSON.parse(JSON.parse(packet).lease).device !== config.startOnPhone
      )
        return false;
      const result = await mailRequest(
        local,
        device,
        account,
        mailbox,
        "presence",
        packet,
      );
      // LAN verification is the admission decision. A lost directory reply
      // must not require another foreground lease after a restart.
      if (gated && !state.active && !state.approved) {
        await commit({ ...state, approved: true });
      }
      await mailRequest(
        remote,
        device,
        account,
        mailbox,
        "presence-bridge",
        JSON.stringify({ lease: packet, result }),
      );
      return true;
    }
    return false;
  }
  // A fresh private bridge may only start after the LAN office verifies
  // a current lease from the configured phone. Never export old LAN mail.
  const activated = Promise.withResolvers();
  if (!gated || state.active === true) activated.resolve();
  async function round() {
    const starting = gated && state.active !== true;
    if (starting && state.approved !== true) {
      try {
        if (!(await forwardPresence())) return false;
      } catch (error) {
        // A stale lease is not a bridge revocation. A new lease will wake us.
        if (error.status === 403) return false;
        throw error;
      }
    }
    let full = false;
    for (const [direction, source, target] of [
      ["outbound", local, remote],
      ["inbound", remote, local],
    ]) {
      let cursor = state[direction];
      let page;
      for (let n = 0; n < 32; n++) {
        if (!page?.items.length && (!page || page.more))
          page = await mailRequest(
            source,
            device,
            account,
            mailbox,
            "read",
            cursor,
            true,
          );
        const items = page.items;
        if (!items.length) {
          if (starting && direction === "outbound") {
            await commit({
              ...state,
              active: true,
              outbound: cursor,
              excluded: [...excluded],
            });
            activated.resolve();
          }
          break;
        }
        const item = items.shift();
        if (
          typeof item.event !== "string" ||
          item.event.length > 128 * 1024 ||
          !Number.isSafeInteger(item.cursor) ||
          item.cursor <= cursor
        )
          throw Error("Invalid mailbox page");
        const wire = unhex(item.event, item.event.length / 2);
        if (
          item.id !== hex(wire.subarray(0, 32)) ||
          !(await verifyEnvelope(wire, mailbox))
        )
          throw Error("Invalid opaque envelope");
        cursor = item.cursor;
        if (starting && direction === "outbound") {
          excluded.add(item.id);
          if (excluded.size > limit) throw Error("Too many prior envelopes");
          if (n === 31) {
            await commit({
              ...state,
              outbound: cursor,
              excluded: [...excluded],
            });
            return true;
          }
          continue;
        }
        if (direction !== "outbound" || !excluded.has(item.id))
          await mailRequest(target, device, account, mailbox, "deposit", wire);
        const next = { ...state, [direction]: item.cursor };
        await commit(next);
        if (n === 31) full = true;
      }
    }
    if (config.presence === true && !starting) {
      try {
        await forwardPresence();
      } catch {
        // The next lease can renew presence. Never report the
        // committed mailbox cursors as a failed transfer or log a lease.
        process.stderr.write("Mail synced. Presence refresh unavailable.\n");
      }
    }
    return full;
  }
  if (!watch) return round();
  // One writer services both sources. Keep one pending bit, even under a
  // burst, and never hold up a remote wake behind a quiet local request.
  let pending = false,
    wake;
  function changed() {
    pending = true;
    wake?.();
  }
  async function reconnect(run) {
    let backoff = 1000;
    for (;;) {
      try {
        await run(() => {
          backoff = 1000;
        });
      } catch (error) {
        if (error.status === 403) throw Error("Bridge access denied");
        if (error.status === 400 || error.status === 404)
          throw Error("Office lacks watch support");
      }
      await delay(backoff);
      backoff = Math.min(60000, backoff * 2);
    }
  }
  let advance;
  async function localChanges(ready) {
    for (;;) {
      const cursor = state.outbound;
      const { items } = await mailRequest(
        local,
        device,
        account,
        mailbox,
        "watch",
        cursor,
      );
      ready();
      if (items.length && state.outbound === cursor) {
        changed();
        await new Promise((resolve) => {
          advance = resolve;
        });
      }
    }
  }
  async function pump(ready) {
    let next = 0;
    for (;;) {
      if (!pending)
        await new Promise((resolve) => {
          wake = resolve;
        });
      wake = undefined;
      if (next > Date.now()) await delay(next - Date.now());
      pending = false;
      next = Date.now() + 150;
      if (await round()) changed();
      ready();
      advance?.();
      advance = undefined;
    }
  }
  await Promise.all([
    activated.promise.then(() => reconnect(localChanges)),
    reconnect((ready) =>
      listen(remote, device, account, mailbox, changed, ready),
    ),
    reconnect(async (ready) => {
      changed();
      await pump(ready);
    }),
  ]);
}

export async function listen(office, device, account, mailbox, changed, ready) {
  const proof = await mailProof(
    office,
    device,
    account,
    mailbox,
    "presence-bridge",
    '{"subscribe":true}',
  );
  const url = new URL("/v1/wake", office.url);
  url.protocol = "wss:";
  const socket = new WebSocket(url, [
    "mt-wake-v1",
    Buffer.from(JSON.stringify(proof)).toString("base64url"),
  ]);
  return watchSocket(socket, changed, ready);
}

// A local proxy can keep TCP open long after its upstream path disappeared.
// Older offices are receive-only. Only probe after explicit negotiation.
export function watchSocket(socket, changed, ready) {
  return new Promise((resolve, reject) => {
    let enabled = false,
      settled = false;
    let timer = setTimeout(expire, 15000);
    function finish(error) {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
      if (error) reject(error);
      else resolve();
    }
    function expire() {
      finish(Error("Bridge notification timeout"));
      socket.close();
    }
    function idle() {
      clearTimeout(timer);
      if (enabled)
        timer = setTimeout(() => {
          timer = setTimeout(expire, 10000);
          try {
            socket.send("ping");
          } catch {
            expire();
          }
        }, 25000);
    }
    socket.onopen = () => {
      idle();
      ready();
      changed();
    };
    socket.onmessage = (event) => {
      if (event.data === "heartbeat-v1") enabled = true;
      else if (event.data === "changed") changed();
      else if (event.data !== "pong") return;
      idle();
    };
    socket.onerror = () =>
      finish(Error("Bridge notification connection failed"));
    socket.onclose = (event) => {
      if (event.code === 1008 || event.code === 1000)
        finish(
          Object.assign(Error("Bridge subscription ended"), { status: 403 }),
        );
      else finish();
    };
  });
}
if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  if (args.length !== 2 || !["keygen", "bridge", "watch"].includes(args[0]))
    throw Error(
      "Usage: node office-cli.mjs keygen KEY_FILE | bridge CONFIG_FILE | watch CONFIG_FILE",
    );
  if (args[0] === "keygen") await generateKey(args[1]);
  else await bridge(resolve(args[1]), args[0] === "watch");
}
