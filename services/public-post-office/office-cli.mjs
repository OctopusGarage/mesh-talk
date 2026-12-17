// Run on a host with HTTPS access to both post offices. The bridge has a
// scoped transport credential and never receives mailbox decryption keys.
import {
  readFile,
  open,
  rename,
  unlink,
  opendir,
  stat,
} from "node:fs/promises";
import { basename, dirname, resolve } from "node:path";
import { randomUUID } from "node:crypto";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import {
  attachOfficeSession,
  mailRequest,
  mailProof,
} from "../../packages/web-protocol/office-request.js";
import { hex, unhex } from "../../packages/web-protocol/wire.js";
import { verifyEnvelope } from "../../packages/web-protocol/envelope.js";
import { acquireWriterLease } from "./node-writer-lease.mjs";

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
  if (
    config.discover === true &&
    mailbox === undefined &&
    local.key !== remote.key
  )
    return { config, device, statePath: localPath(config.cursorFile) };
  unhex(mailbox, 32);
  if (!mailbox.startsWith("4d544633") || local.key === remote.key)
    throw Error("Expected one federated mailbox and two distinct offices");
  return { config, device, statePath: localPath(config.cursorFile) };
}
function bridgeLifetime(parent) {
  const retired = new AbortController();
  const signal = parent
    ? AbortSignal.any([retired.signal, parent])
    : retired.signal;
  return {
    signal,
    async join(workers) {
      const tasks = workers.map(async (run) => {
        try {
          await run();
        } catch (error) {
          if (!signal.aborted) throw error;
        }
      });
      try {
        await Promise.all(tasks);
      } finally {
        retired.abort();
        await Promise.allSettled(tasks);
      }
    },
  };
}

function waitForWake(signal, register) {
  return new Promise((resolve) => {
    function wake() {
      signal.removeEventListener("abort", wake);
      resolve();
    }
    if (signal.aborted) return wake();
    signal.addEventListener("abort", wake, { once: true });
    register(wake);
  });
}

export async function bridge(path, watch, signal) {
  if (signal?.aborted) return;
  const { config, device, statePath } = await bridgeSettings(path);
  if (signal?.aborted) return;
  const { mailbox, remote } = config;
  const runtime = bridgeLifetime(signal);
  // Bound sustained work below the 60 challenge/minute limit. A short burst
  // can drain immediately. Queue only operation admission, never network I/O.
  const admissions = [];
  remote.admit = async (optional = false) => {
    for (;;) {
      const now = performance.now();
      while (admissions.length && admissions[0] <= now - 60000)
        admissions.shift();
      if (optional && admissions.length >= 40)
        throw Error("Presence budget exhausted");
      if (admissions.length < 54) {
        admissions.push(now);
        return;
      }
      await delay(admissions[0] + 60001 - now, undefined, {
        signal: runtime.signal,
      });
    }
  };
  if (config.discover === true && (mailbox !== undefined || config.startOnPhone))
    throw Error("Account discovery cannot override a pinned mailbox");
  const lease = acquireWriterLease(statePath + ".writer.sqlite", "bridge cursor");
  try {
    if (config.discover === true)
      return await discover(config, device, statePath, watch, runtime);
    return await transfer(config, device, statePath, watch, runtime);
  } finally {
    lease.close();
  }
}
const IN = 1,
  OUT = 2,
  LEASE = 4,
  ALL = IN | OUT | LEASE;
export function bridgeWork(kind) {
  return kind === "mail"
    ? IN
    : kind === "local"
      ? OUT
      : kind === "presence"
        ? LEASE
        : ALL;
}
export async function transfer(
  config,
  device,
  statePath,
  watch,
  runtime = bridgeLifetime(),
) {
  const { signal } = runtime;
  const { account, mailbox } = config;
  const local = { ...config.local, lifetimeSignal: signal };
  const remote = { ...config.remote, lifetimeSignal: signal };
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
  // A signed target receipt identifies the exact echo in the reverse stream.
  // Eviction and restart only cost an idempotent deposit.
  const echoes = { inbound: new Map(), outbound: new Map() };
  async function commit(next) {
    signal.throwIfAborted();
    const temp = statePath + "." + randomUUID();
    try {
      await write(temp, next);
      signal.throwIfAborted();
      await rename(temp, statePath);
      state = next;
    } catch (error) {
      if (error.code !== "EEXIST") await unlink(temp).catch(() => {});
      throw error;
    }
  }
  const leaseOffice =
    config.discover && remote.admit
      ? { ...remote, admit: () => remote.admit(true) }
      : remote;
  async function forwardPresence() {
    const { packet } = await mailRequest(
      leaseOffice,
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
        leaseOffice,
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
  let activate;
  let active = !gated || state.active === true;
  async function round(work = ALL) {
    signal.throwIfAborted();
    const starting =
      (gated || config.discover === true) && state.active !== true;
    if (starting && gated && state.approved !== true) {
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
      if (!starting && !(work & (direction === "outbound" ? OUT : IN)))
        continue;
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
            active = true;
            activate?.();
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
        const seen = echoes[direction];
        if (
          seen.get(item.cursor) !== item.id &&
          (direction !== "outbound" || !excluded.has(item.id))
        ) {
          const receipt = await mailRequest(
            target,
            device,
            account,
            mailbox,
            "deposit",
            wire,
          );
          const reverse = direction === "outbound" ? "inbound" : "outbound";
          if (receipt.cursor > state[reverse]) {
            const ids = echoes[reverse];
            ids.set(receipt.cursor, item.id);
            if (ids.size > 32) ids.delete(ids.keys().next().value);
          }
        }
        seen.delete(item.cursor);
        const next = { ...state, [direction]: item.cursor };
        await commit(next);
        if (n === 31) full = true;
      }
    }
    if (config.presence === true && !starting && work & LEASE) {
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
  if (config.discover === true)
    return { round, forwardPresence, cursor: () => state.outbound };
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
    while (!signal.aborted) {
      try {
        await run(() => {
          backoff = 1000;
        });
      } catch (error) {
        if (error.status === 403) throw Error("Bridge access denied");
        if (error.status === 400 || error.status === 404)
          throw Error("Office lacks watch support");
      }
      await delay(backoff, undefined, { signal });
      backoff = Math.min(60000, backoff * 2);
    }
  }
  let advance;
  async function localChanges(ready) {
    if (!active) await waitForWake(signal, (resolve) => (activate = resolve));
    activate = undefined;
    while (!signal.aborted) {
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
        await waitForWake(signal, (resolve) => (advance = resolve));
        advance = undefined;
      }
    }
  }
  async function pump(ready) {
    let next = 0;
    while (!signal.aborted) {
      if (!pending) await waitForWake(signal, (resolve) => (wake = resolve));
      wake = undefined;
      if (signal.aborted) break;
      if (next > Date.now())
        await delay(next - Date.now(), undefined, { signal });
      pending = false;
      next = Date.now() + 150;
      if (await round()) changed();
      ready();
      advance?.();
      advance = undefined;
    }
  }
  await runtime.join([
    () => reconnect(localChanges),
    () =>
      reconnect((ready) =>
        listen(remote, device, account, mailbox, changed, ready),
      ),
    () => reconnect(async (ready) => {
      changed();
      await pump(ready);
    }),
  ]);
}

// A single inventory socket per account wakes a serialized writer. Bound
// local long polls independently of the number of conversations.
async function discover(config, device, path, watch, runtime) {
  const { signal } = runtime;
  const { account } = config;
  const local = { ...config.local, lifetimeSignal: signal };
  const remote = { ...config.remote, lifetimeSignal: signal };
  const control = "4d544633" + "00".repeat(28);
  const valid = (id) =>
    typeof id === "string" && /^4d544633[a-f0-9]{56}$/.test(id);
  const skip = new Set(config.exclude ?? []);
  if (![...skip].every(valid)) throw Error("Invalid exclusions");
  const routes = new Map(),
    pending = new Map(),
    polling = new Set(),
    sent = new Set();
  const sleepers = new Set();
  let busy,
    wake,
    inventory = true;
  function resumePolls() {
    for (const done of sleepers) done();
    sleepers.clear();
  }
  function changed(id, kind) {
    if (signal.aborted) return;
    if (!id) inventory = true;
    else if (valid(id) && !skip.has(id)) {
      if (pending.size >= 256 && !pending.has(id)) return retryInventory();
      const work = bridgeWork(kind);
      pending.set(id, (pending.get(id) ?? 0) | work);
    }
    wake?.();
  }
  async function refresh() {
    const reply = await mailRequest(
      remote,
      device,
      account,
      control,
      "presence-bridge",
      '{"discover":true}',
    );
    if (
      !Array.isArray(reply.mailboxes) ||
      reply.mailboxes.length > 256 ||
      !reply.mailboxes.every(valid) ||
      !Array.isArray(reply.denied) ||
      reply.denied.length > 256
    )
      throw Error("Invalid account inventory");
    const unavailable = new Set();
    for (const notice of reply.denied) {
      if (notice.account !== account || !/^[a-f0-9]{64}$/.test(notice.device))
        throw Error("Wrong account");
      for (const target of [local, ...(config.revocationTargets ?? [])]) {
        const key = target.url + notice.device;
        if (sent.has(key) || unavailable.has(target.url)) continue;
        try {
          const url = new URL("/v1/deny", target.url);
          if (url.protocol !== "https:") throw Error();
          const r = await fetch(url, {
            method: "POST",
            redirect: "error",
            signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]),
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(notice),
          });
          if (!r.ok || !(await r.json()).denied) throw Error();
          sent.add(key);
        } catch {
          if (!watch) throw Error("Revocation delivery failed");
          unavailable.add(target.url);
          retryInventory();
        }
      }
    }
    const active = new Set(reply.mailboxes);
    // Retain recent local cursors across a public restart or a migration
    // from individual bridge jobs. transfer() validates the entire scope
    // before it may use a saved cursor. Never scan unrelated file contents.
    const prefix = basename(path) + ".";
    for await (const entry of await opendir(dirname(path))) {
      signal.throwIfAborted();
      if (active.size >= 256) break;
      if (!entry.isFile() || !entry.name.startsWith(prefix)) continue;
      const id = entry.name.slice(prefix.length);
      if (!valid(id) || active.has(id)) continue;
      const info = await stat(path + "." + id);
      if (info.mtimeMs > Date.now() - 7 * 86400000) active.add(id);
    }
    for (const id of routes.keys()) if (!active.has(id)) routes.delete(id);
    for (const id of active) changed(id);
  }
  let retry;
  function retryInventory() {
    if (!signal.aborted && !retry)
      retry = setTimeout(() => {
        retry = undefined;
        changed();
      }, 30000);
  }
  // Presence never commits a cursor in account mode. Keep one request chain
  // independent of the mail writer, coalescing renewals by active route.
  const leases = new Set();
  let renewing;
  function renew(id) {
    if (signal.aborted) return;
    leases.add(id);
    renewing ??= drainPresence();
  }
  async function drainPresence() {
    try {
      for (const key of leases) {
        if (signal.aborted) break;
        leases.delete(key);
        try {
          await routes.get(key)?.forwardPresence();
        } catch {
          // Expired or rate limited leases are superseded by the next renewal.
        }
      }
    } finally {
      renewing = undefined;
    }
  }
  async function run(id, work) {
    if (!routes.has(id)) {
      if (routes.size >= 256) {
        retryInventory();
        return;
      }
      work = ALL;
      routes.set(
        id,
        await transfer(
          { ...config, mailbox: id, presence: true },
          device,
          path + "." + id,
          false,
          runtime,
        ),
      );
    }
    const mail = watch ? work & (IN | OUT) : work;
    if (mail && (await routes.get(id).round(mail))) changed(id);
    if (watch && work & LEASE) renew(id);
  }
  async function writer() {
    do {
      signal.throwIfAborted();
      if (inventory) {
        inventory = false;
        try {
          await refresh();
        } catch (error) {
          if (!watch || error.status === 403) throw error;
          retryInventory();
        }
      }
      const [id] = pending.keys();
      if (id) {
        const work = pending.get(id);
        pending.delete(id);
        busy = id;
        try {
          await run(id, work);
        } catch (error) {
          if (!watch || error.status === 403) throw error;
          retryInventory();
        } finally {
          busy = undefined;
          resumePolls();
        }
      } else if (watch && !inventory)
        await waitForWake(signal, (resolve) => (wake = resolve));
      wake = undefined;
    } while (!signal.aborted && (watch || pending.size));
  }
  async function poll() {
    while (!signal.aborted) {
      const id = [...routes.keys()].find(
        (k) => busy !== k && !polling.has(k) && !pending.has(k),
      );
      if (!id) {
        await waitForWake(signal, (resolve) => sleepers.add(resolve));
        continue;
      }
      const route = routes.get(id);
      routes.delete(id);
      routes.set(id, route);
      polling.add(id);
      try {
        const cursor = route.cursor();
        const { items } = await mailRequest(
          local,
          device,
          account,
          id,
          "watch",
          cursor,
        );
        if (items.length && route.cursor() === cursor) changed(id, "local");
      } catch {
        await delay(5000, undefined, { signal });
      } finally {
        polling.delete(id);
      }
    }
  }
  async function subscribe() {
    let wait = 1000;
    while (!signal.aborted) {
      try {
        await listen(
          { ...remote, directional: true },
          device,
          account,
          control,
          changed,
          () => {
            wait = 1000;
          },
        );
      } catch (error) {
        if (error.status === 403) throw error;
      }
      await delay(wait, undefined, { signal });
      wait = Math.min(wait * 2, 60000);
    }
  }
  try {
    if (watch) await runtime.join([subscribe, writer, poll, poll]);
    else await writer();
  } finally {
    clearTimeout(retry);
    await renewing;
  }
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
  office.lifetimeSignal?.throwIfAborted();
  if (office.directional) proof.directional = true;
  const url = new URL("/v1/wake", office.url);
  url.protocol = "wss:";
  // An inventory session carries only signed discovery requests. Individual
  // mailbox transfers keep their own scope and use HTTPS in account mode.
  const duplex = office.directional
    ? proof.inventoryDuplex === 2
    : proof.duplex === 2;
  const socket = new WebSocket(url, [
    duplex ? "mt-mail-v2" : "mt-wake-v1",
    Buffer.from(JSON.stringify(proof)).toString("base64url"),
  ]);
  return watchSocket(
    socket,
    changed,
    ready,
    duplex && { office, proof },
    office.lifetimeSignal,
  );
}

// A local proxy can keep TCP open long after its upstream path disappeared.
// Older offices are receive-only. Only probe after explicit negotiation.
export function watchSocket(socket, changed, ready, session, signal) {
  const controller = new AbortController();
  let reply;
  return new Promise((resolve, reject) => {
    let enabled = false,
      settled = false;
    let timer = setTimeout(expire, 15000);
    function finish(error) {
      if (settled) return;
      settled = true;
      controller.abort();
      clearTimeout(timer);
      signal?.removeEventListener("abort", stop);
      socket.onopen = socket.onmessage = socket.onclose = socket.onerror = null;
      if (error) reject(error);
      else resolve();
    }
    function stop() {
      finish();
      socket.close();
    }
    if (signal?.aborted) return stop();
    signal?.addEventListener("abort", stop, { once: true });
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
      if (settled) return;
      if (session && socket.protocol === "mt-mail-v2")
        reply = attachOfficeSession(
          session.office,
          session.proof,
          socket,
          controller.signal,
          expire,
        );
      idle();
      ready();
      changed();
    };
    socket.onmessage = (event) => {
      if (settled) return;
      if (event.data === "heartbeat-v1") enabled = true;
      else if (event.data === "changed") changed();
      else if (
        typeof event.data === "string" &&
        /^(changed|presence|mail)\/4d544633[a-f0-9]{56}$/.test(event.data)
      )
        changed(event.data.slice(-64), event.data.split("/")[0]);
      else if (
        reply &&
        typeof event.data === "string" &&
        event.data.startsWith("{")
      )
        return reply(event.data);
      else if (event.data !== "pong") return;
      idle();
    };
    socket.onerror = () => {
      finish(Error("Bridge notification connection failed"));
      socket.close();
    };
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
  else {
    const stop = new AbortController();
    const retire = () => stop.abort();
    process.on("SIGINT", retire);
    process.on("SIGTERM", retire);
    try {
      await bridge(resolve(args[1]), args[0] === "watch", stop.signal);
    } catch (error) {
      if (!stop.signal.aborted) throw error;
    } finally {
      process.off("SIGINT", retire);
      process.off("SIGTERM", retire);
    }
  }
}
