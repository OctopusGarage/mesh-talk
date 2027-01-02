import { PeerRoutes, decodePeerFrame, peerConfig, setupPeers, enqueuePeers, receivePeer, drainPeers } from "./office-peers.mjs";
import { AccountChallenges } from "./challenges.mjs";
import { admittedPartition, directAccounts, directTarget, expireTransit, policy, publishTransit, routeTransit, setupTransit,
  transitState, transitCapacity, transitNetwork, transitRoutes, transitPage, transitEcho, withdrawTransit } from "./transit.mjs";
import { Availability, DirectoryInterests, PublicAnnouncements, directoryPins } from "./availability.mjs";
import { setup, clear, mobile, arm, enqueue, enqueueInbox, drain } from "./mobile.mjs";
import {
  officeSigningKey as signingKey,
  signOfficeMessage as nodeSignature,
  exportOfficeSnapshot,
  importOfficeSnapshot,
} from "./office-snapshot.mjs";

import {
  bytes,
  digest,
  hex,
  join,
  text,
  verify,
} from "../../packages/web-protocol/envelope.js";

const limit = 128 * 1024;
const maximumRows = 256;
const control = "4d544633" + "00".repeat(28);
const response = (body, status = 200, headers = {}) =>
  Response.json(body, {
    status,
    headers: { ...headers, "Cache-Control": "no-store" },
  });
// Provider storage exhaustion affects every mailbox on this deployment.
// Do not confuse a rejected account, a full mailbox, or a programming error
// with that condition. Only expose a bounded retry hint to admitted callers.
function storageExhausted(error) {
  // A cold object may fail before handle() runs. An RPC or initialization
  // error can wrap the provider's separate read or write limit message.
  for (let depth = 0; error && depth < 3; depth++, error = error.cause) {
    if (typeof error.message === "string" &&
        /Exceeded allowed rows (?:read(?: or written)?|written) in Durable Objects free tier\b/.test(error.message))
      return true;
  }
  return false;
}
function unavailable(cors = {}) {
  const day = 86_400_000;
  const seconds = Math.min(300, Math.ceil((day - Date.now() % day) / 1000));
  return response({}, 503, {
    ...cors,
    "Access-Control-Expose-Headers": "Retry-After, Mesh-Talk-Unavailable",
    "Mesh-Talk-Unavailable": "storage-quota",
    "Retry-After": String(seconds),
  });
}
async function readBody(request, action) {
  if (Number(request.headers.get("Content-Length")) > limit)
    throw Error("Body too large");
  const reader = request.body?.getReader();
  if (!reader) throw Error("Missing body");
  const chunks = [];
  let size = 0;
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    size += value.length;
    if (size > limit) {
      await reader.cancel();
      throw Error("Body too large");
    }
    chunks.push(value);
  }
  const frame = join(...chunks);
  if (action === "federate" && request.headers.get("Content-Type") === "application/octet-stream")
    return decodePeerFrame(frame);
  return JSON.parse(new TextDecoder().decode(frame));
}
const validId = (value) =>
  typeof value === "string" && /^[a-f0-9]{64}$/.test(value);
async function officeSignature(env, client) {
  return nodeSignature(
    await signingKey(env),
    ["mesh-talk-public-office-identity-v1", client].join("\n"),
  );
}
const mailboxId = (value) => validId(value) && value.startsWith("4d544633");
const actions = [
  "mobile",
  "identity",
  "federate",
  "grant",
  "revoke",
  "disable",
  "challenge",
  "directory",
  "presence",
  "presence-bridge",
  "deposit",
  "read",
];
// Transport a single-use proof in the upgrade header, never in the URL.
// Each operation on the upgraded socket still requires a fresh proof.
const pushInbox = '{"subscribe":true,"inbox":1,"push":1}';
const inboxPacket = packet => packet === accountInbox || packet === pushInbox;
const accountInbox = '{"subscribe":true,"inbox":1}';
function subscription(request) {
  const header = request.headers.get("Sec-WebSocket-Protocol") ?? "";
  if (
    header.length > 4096 ||
    !/^mt-mail-v2, *[a-zA-Z0-9_-]+$/.test(header)
  )
    return;
  try {
    const proof = JSON.parse(
      atob(
        header.split(",")[1].trim().replaceAll("-", "+").replaceAll("_", "/"),
      ),
    );
    if (validId(proof?.account) && (proof.packet === '{"subscribe":true}' || inboxPacket(proof.packet)))
      return proof;
  } catch {
    return;
  }
}
export const office = {
  async fetch(request, env, checks) {
    if (env.OFFICE_MIGRATION_ACCOUNT) return response({}, 503);
    const origin = request.headers.get("Origin");
    if (origin !== null && !checks.pwaOrigins(env.PWA_ORIGIN).includes(origin))
      return response({}, 403);
    const { pathname } = new URL(request.url);
    const phone = pathname === "/v1/events";
    const desktop = pathname === "/v1/device-events";
    if (phone || desktop || pathname === "/v1/wake") {
      const proof = subscription(request);
      if (
        request.method !== "GET" ||
        request.headers.get("Upgrade")?.toLowerCase() !== "websocket" ||
        (phone
          ? !origin
          : request.headers.has("Origin")) ||
        !proof ||
        !admittedPartition(env,proof.account)
      )
        return response({}, 403);
      try {
        return await env.MAIL.getByName(proof.account).fetch(request);
      } catch (error) {
        if (storageExhausted(error)) return unavailable();
        throw error;
      }
    }
    const action = pathname.slice(4);
    if (
      pathname !== "/v1/" + action ||
      !actions.includes(action)
    )
      return response({}, 404);
    const cors = {
      ...(origin ? { "Access-Control-Allow-Origin": origin } : {}),
      "Access-Control-Allow-Methods": "POST",
      "Access-Control-Allow-Headers": "Content-Type",
      Vary: "Origin",
    };
    if (request.method === "OPTIONS")
      return new Response(null, {
        status: 204,
        // Cache only the browser preflight. The current origin allowlist and
        // device grants are still enforced on every operation.
        headers: { ...cors, "Access-Control-Max-Age": "600" },
      });
    if (request.method !== "POST") return response({}, 405, cors);
    const admin = ["grant", "revoke", "disable"].includes(action);
    if (
      admin &&
      (origin ||
        !/^Bearer [^ ]{32,}$/.test(
          request.headers.get("Authorization") ?? "",
        ) ||
        !env.ADMIN_TOKEN_HASH ||
        hex(await digest(text(request.headers.get("Authorization") ?? ""))) !==
          env.ADMIN_TOKEN_HASH)
    )
      return response({}, 403, cors);
    let body;
    try {
      body = await readBody(request, action);
    } catch {
      return response({}, 400, cors);
    }
    if (action === "federate") {
      if (origin !== null) return response({}, 403);
      const accepted = await receivePeer(env, checks, body);
      if (!accepted) return response({}, 403);
      const { b, delivery } = accepted;
      const [status,value] = await env.MAIL.getByName(b.account).handle(
        "deposit", b, false, null, null, delivery);
      await signReply(checks, env, "deposit", b, status, value);
      return response(value, status);
    }
    if (action === "identity") {
      if (!validId(body?.client)) return response({}, 400, cors);
      const signature = await officeSignature(env, body.client);
      return Response.json(
        { signature, accountAccess: true, ...(body.federate === 2 && env.OFFICE_FEDERATION ? {federate:2} : {}) },
        { headers: { ...cors, "Cache-Control": "no-store" } },
      );
    }
    // Cap object creation at provisioned accounts. The account is its root public key.
    if (
      !validId(body?.account) ||
      !admittedPartition(env,body.account)
    )
      return response({}, 403, cors);
    let result;
    try {
      result = await env.MAIL.getByName(body.account).handle(action, body, false, origin);
    } catch (error) {
      if (storageExhausted(error)) return unavailable(cors);
      throw error;
    }
    const [status, value] = result;
    await signReply(checks, env, action, body, status, value);
    return Response.json(value, {
      status,
      headers: {
        ...cors, "Cache-Control": "no-store",
        ...(action === "challenge" && status === 429
          ? { "Retry-After": "5", "Access-Control-Expose-Headers": "Retry-After" }
          : {}),
      },
    });
  },
};

// Same device fingerprint and coturn REST window as the native issuer.
// Only an authenticated live socket reaches this branch. No durable writes.
async function turnReply(env, device, nonce, frame, now) {
  const raw = env.TURN_ISSUER_CONFIG;
  if (!raw || typeof raw !== "string" || text(raw).length > 65536) return [403, {}];
  let config;
  try {
    config = JSON.parse(raw);
  } catch {
    return [403, {}];
  }
  const { urls, allowed_devices: devices, shared_secret: secret, stun_urls: stun = [] } = config ?? {};
  const valid = (list, prefix) => Array.isArray(list) && list.length <= 4 &&
    list.every((url) => typeof url === "string" && text(url).length <= 512 && prefix.test(url));
  if (
    typeof secret !== "string" || text(secret).length < 32 || text(secret).length > 512 ||
    !valid(urls, /^turns?:[^/@#\s]+$/) || !urls.length ||
    !valid(stun, /^stun:[^/@#?\s]+$/) ||
    !Array.isArray(devices) || devices.length > 1024 ||
    !devices.every((id) => typeof id === "string" && /^[a-f0-9]{32}$/.test(id))
  ) return [403, {}];
  const id = hex((await digest(join(text("mesh-talk-id-v1"), bytes(device, 32)))).slice(0, 16));
  if (!devices.includes(id)) return [403, {}];
  const username = (Math.floor(now / 1800000) + 2) * 1800 + ":" + id;
  const key = await crypto.subtle.importKey("raw", text(secret), { name: "HMAC", hash: "SHA-1" }, false, ["sign"]);
  const mac = await crypto.subtle.sign("HMAC", key, text(username));
  const credential = btoa(String.fromCharCode(...new Uint8Array(mac)));
  const servers = JSON.stringify([{ urls, username, credential }, ...(stun.length ? [{ urls: stun }] : [])]);
  if (text(servers).length > 8192) return [403, {}];
  const signature = await nodeSignature(await signingKey(env),
    ["mesh-talk-live-turn-v1", nonce, frame.visit, servers].join("\n"));
  if (frame.expires <= Date.now()) return [403, {}];
  return [200, { servers, signature }];
}

async function signReply(checks, env, action, body, status, value) {
  if (action === "presence-bridge" && status === 200 && value.denied?.length) {
    const key = await signingKey(env);
    value.denied = await Promise.all(
      value.denied.map(async (device) => ({
        account: body.account,
        device,
        signature: await nodeSignature(
          key,
          ["mesh-talk-office-deny-v1", body.account, device].join("\n"),
        ),
      })),
    );
  }
  const rows = action === "deposit" && (status === 200 || status === 201)
    ? [value] : action === "read" && body.lifetime === 1 && status === 200 ? value.items : [];
  if (!rows.length) return;
  const key = await signingKey(env);
  await Promise.all(rows.map(async row => {
    row.signature = await nodeSignature(key, checks.custodyText(
      body.account, body.mailbox, row.id, row.cursor, row.expires,
    ));
  }));
}

function pruneAlerts(sql) {
  if (!sql.exec("SELECT 1 FROM account_access").toArray().length) {
    sql.exec("DELETE FROM alerts WHERE json_extract(subscription,'$.inbox') IS NOT NULL");
    sql.exec(
      "DELETE FROM alerts WHERE NOT EXISTS (SELECT 1 FROM grants g WHERE g.device=alerts.device AND g.mailbox=alerts.mailbox) AND NOT EXISTS (SELECT 1 FROM paired_access p WHERE p.mailbox=alerts.mailbox)",
    );
  }
}

// Calculate a prefix without mutating custody. The protocol's normal admission
// decision owns both limits. Neither sender clocks nor expiry order set age.
function oldestPrefix(sql, usage, decide) {
  const fits = value => value === "Append" || value === "AppendAndNotify";
  if (!fits(decide({ n: 0, bytes: 0 }))) return;
  let { n, bytes } = usage;
  for (const row of sql.exec("SELECT cursor,length(wire) AS size FROM mail ORDER BY cursor")) {
    n--;
    bytes -= row.size;
    const decision = decide({ n, bytes });
    if (fits(decision)) return { cursor: row.cursor, count: usage.n - n, decision };
  }
}

// A federated peer may still hold the evicted copy. Fence late reimports by
// outer id only, until the original deadline or 1,024 more evictions.
function retirePrefix(sql, cursor) {
  sql.exec("INSERT OR REPLACE INTO mail_retired(id,expires) SELECT id,expires FROM mail WHERE cursor<=? ORDER BY cursor", cursor);
  sql.exec("DELETE FROM mail_retired WHERE rowid <= (SELECT MAX(rowid) FROM mail_retired) - 1024");
  sql.exec("DELETE FROM transit_mail WHERE cursor<=?", cursor);
  sql.exec("DELETE FROM mail WHERE cursor<=?", cursor);
}

export function accountClass(Base, checks) {
  function certified(b) {
    return (
      typeof b.certificate === "string" &&
      /^[a-f0-9]{128}$/.test(b.certificate) &&
      checks.verifyCertificate(
        bytes(b.account, 32),
        bytes(b.device, 32),
        bytes(b.certificate, 64),
      )
    );
  }

  return class extends Base {
    constructor(ctx, env) {
      super(ctx, env);
      // Keep idle proxy paths alive without waking a hibernating mailbox.
      ctx.setWebSocketAutoResponse?.(
        new WebSocketRequestResponsePair("ping", "pong"),
      );
      this.sql = ctx.storage.sql;
      setup(this.sql);
      setupTransit(this.sql);
      this.config = env;
      // Presence is ephemeral. Reopening an object requires a fresh signed lease.
      this.leases = new Map();
      this.availability = new Availability(checks.availability);
      this.interests = new DirectoryInterests(checks.availability);
      this.broadcasts = new PublicAnnouncements(checks.availability);
      this.synced = new WeakSet();
      this.busy = new WeakSet();
      // A receive permit belongs to this socket generation, never to storage.
      this.live = new WeakMap();
      this.viewers = new WeakMap();
      this.sql.exec(
        "CREATE TABLE IF NOT EXISTS account_bridges(device TEXT PRIMARY KEY); CREATE TABLE IF NOT EXISTS routes(mailbox TEXT PRIMARY KEY,expires INTEGER);CREATE TABLE IF NOT EXISTS account_access(id INTEGER PRIMARY KEY CHECK(id=1)); CREATE TABLE IF NOT EXISTS directory(device TEXT, mailbox TEXT, revision INTEGER, data TEXT, PRIMARY KEY(device,mailbox));CREATE TABLE IF NOT EXISTS paired_access(bridge TEXT,mailbox TEXT,PRIMARY KEY(bridge,mailbox));CREATE TABLE IF NOT EXISTS revoked(device TEXT PRIMARY KEY)",
      );
      this.sql.exec(
        "CREATE TABLE IF NOT EXISTS bridges(device TEXT, mailbox TEXT, PRIMARY KEY(device,mailbox))",
      );
      this.sql.exec(
        "CREATE TABLE IF NOT EXISTS grants(device TEXT, mailbox TEXT, PRIMARY KEY(device,mailbox)); CREATE TABLE IF NOT EXISTS challenge(nonce TEXT PRIMARY KEY, device TEXT NOT NULL, expires INTEGER NOT NULL); CREATE TABLE IF NOT EXISTS mail(cursor INTEGER PRIMARY KEY AUTOINCREMENT, mailbox TEXT NOT NULL, id TEXT UNIQUE NOT NULL, wire BLOB NOT NULL, expires INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS mail_page ON mail(mailbox,cursor); CREATE TABLE IF NOT EXISTS rate(device TEXT PRIMARY KEY, window INTEGER, attempts INTEGER); CREATE TABLE IF NOT EXISTS settings(disabled INTEGER NOT NULL);",
      );
      setupPeers(this.sql);
      this.peerRoutes = new PeerRoutes();
      this.challenges = new AccountChallenges(this.sql, checks);
      // Both the due sweep and the next alarm must cost only the expired
      // prefix, even when an unrelated push wakes a large mailbox.
      this.sql.exec("CREATE INDEX IF NOT EXISTS mail_expiry ON mail(expires)");
      this.sql.exec("CREATE TABLE IF NOT EXISTS mail_retired(id TEXT PRIMARY KEY,expires INTEGER NOT NULL); CREATE INDEX IF NOT EXISTS retired_expiry ON mail_retired(expires)");
    }
    #snapshotBusy = false;
    // One negative capacity hint per live owner. Never admit a new row from
    // memory. SQLite is authoritative on every append, restart and expiry.
    #pressure;
    #requireMigrationAccount(account, maintenance) {
      const configured = this.config.OFFICE_MIGRATION_ACCOUNT;
      if (
        !(this.config.ACCOUNT_KEYS ?? "").split(",").includes(account) ||
        !this.ctx.id.equals(this.config.MAIL.idFromName(account)) ||
        (maintenance ? account !== configured : configured)
      )
        throw Error("Office snapshot account unavailable");
    }
    async exportSnapshot(account, identity) {
      this.#requireMigrationAccount(account, true);
      return this.#runSnapshot(() =>
        exportOfficeSnapshot(this.ctx.storage, this.config, account, identity, checks),
      );
    }
    async importSnapshot(account, identity, snapshot) {
      this.#requireMigrationAccount(account, true);
      this.#pressure = undefined;
      await this.#runSnapshot(() =>
        importOfficeSnapshot(
          this.ctx.storage,
          this.config,
          account,
          identity,
          snapshot,
          checks,
        ),
      );
    }
    async #runSnapshot(run) {
      if (this.#snapshotBusy)
        throw Error("Office snapshot operation already running");
      this.#snapshotBusy = true;
      try {
        return await run();
      } finally {
        this.#snapshotBusy = false;
      }
    }
    async rearmMigratedAccount(account) {
      this.#requireMigrationAccount(account, false);
      await this.#armStoredWork();
    }
    async fetch(request) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT) return response({}, 503);
      const { pathname } = new URL(request.url);
      const desktop = pathname === "/v1/device-events";
      const phone = desktop || pathname === "/v1/events";
      const b = subscription(request);
      if (!b || (desktop && (request.headers.has("Origin") || !validId(b.device) || !(await certified(b)))))
        return response({}, 403);
      const [status] = await this.handle(phone ? "events" : "presence-bridge", b);
      if (status !== (phone ? 202 : 200)) return response({}, status === 503 ? 503 : 403);
      if (inboxPacket(b.packet) &&
          (pathname !== "/v1/events" || !(await certified(b)) || this.writer(b) !== "AccountPhone"))
        return response({}, 403);
      const tag = b.device + "/" + b.mailbox;
      const tags = [tag, "mail/" + b.mailbox, "device/" + b.device];
      if (phone) {
        if (b.also !== undefined) {
          if (!Array.isArray(b.also) || b.also.length > 2)
            return response({}, 403);
          for (const extra of b.also) {
            if (
              extra?.device !== b.device ||
              extra.account !== b.account ||
              extra.packet !== b.packet ||
              (desktop && !(await certified(extra))) ||
              tags.includes("mail/" + extra.mailbox)
            )
              return response({}, 403);
            const [next] = await this.handle("events", extra);
            if (next !== 202) return response({}, next === 503 ? 503 : 403);
            tags.push(
              "mail/" + extra.mailbox,
              "slot/" + (b.also.indexOf(extra) + 1) + "/" + extra.mailbox,
            );
          }
        }
        if (
          this.ctx.getWebSockets("phone").length >= 32 ||
          this.ctx.getWebSockets("device/" + b.device).length >= 4
        )
          return response({}, 429);
        // Earlier scopes may have changed role while verifying later ones.
        if (![b, ...(b.also ?? [])].every((scope) => checks.publicPhoneWriter(this.writer(scope))))
          return response({}, 403);
        if (inboxPacket(b.packet)) {
          if (this.writer(b) !== "AccountPhone") return response({}, 403);
          tags.push(b.packet === pushInbox ? "push-inbox" : "inbox");
        }
        tags.push("phone");
      } else {
        if (
          !this.bridge(b) &&
          !this.sql
            .exec(
              "SELECT 1 FROM bridges WHERE device=? AND mailbox=?",
              b.device,
              b.mailbox,
            )
            .toArray().length
        )
          return response({}, 403);
        if (b.mailbox === control && !this.bridge(b))
          return response({}, 403);
        if (b.mailbox !== control && b.directional === true)
          tags.push("presence-hints");
        if (this.bridge(b) && b.mailbox === control) {
          tags.push("inventory");
          if (b.directoryHints === 2) tags.push("directory-v2");
          const pins = directoryPins(this.config);
          if (b.directoryHints === 3 && pins?.source === b.account && pins.devices.includes(b.device))
            tags.push("directory-v3");
          if (b.directional === true) tags.push("directional");
        }
        for (const socket of this.ctx.getWebSockets(tag))
          socket.close(1000, "Replaced");
      }
      tags.push("account/" + b.account);
      // Snapshot and registration are synchronous under the same account owner.
      // The primary mailbox already catches up on heartbeat.
      const catchup = inboxPacket(b.packet)
        ? this.sql.exec(
            "SELECT mailbox, MAX(cursor) AS tail FROM mail WHERE expires>? GROUP BY mailbox ORDER BY tail DESC LIMIT 256",
            Date.now(),
          ).toArray().filter(({mailbox}) => !tags.includes("mail/" + mailbox) &&
              this.writer({device: b.device, mailbox}) === "AccountPhone")
          .map(({mailbox,tail}) => "inbox/" + mailbox + "/" + tail)
        : [];
      if (tags.includes("directory-v3")) catchup.push("directory/ready");
      if (this.ctx.upgrade) return this.ctx.upgrade(tags, catchup);
      const [client, server] = Object.values(new WebSocketPair());
      this.ctx.acceptWebSocket(server, tags);
      server.send("heartbeat-v1");
      for (const hint of catchup) server.send(hint);
      return new Response(null, {
        status: 101,
        webSocket: client,
        headers: {
          "Sec-WebSocket-Protocol": "mt-mail-v2",
        },
      });
    }
    sendSocket(socket, message) {
      if (this.ctx.sendSocket) this.ctx.sendSocket(socket, message);
      else socket.send(message);
    }
    async webSocketMessage(socket, message) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT)
        return socket.close(1012, "Office maintenance");
      // Durable Object tags survive hibernation. Never trust a frame to select
      // an account, a different subscription, or an administrative operation.
      const tags = this.ctx.getTags(socket);
      if (
        typeof message !== "string" ||
        message.length > limit ||
        this.busy.has(socket)
      )
        return socket.close(1008, "Invalid frame");
      this.busy.add(socket);
      try {
        const { id, action, body } = JSON.parse(message);
        const inventory = tags.includes("inventory");
        const challenge =
          action === "challenge" && validId(body?.client) &&
          (inventory || tags.includes("mail/" + body.mailbox));
        const lookup =
          inventory &&
          action === "presence-bridge" &&
          body?.mailbox === control &&
          (body.packet === '{"discover":true}' ||
            (tags.includes("directory-v3") && typeof body.packet === "string" &&
              JSON.parse(body.packet)?.broadcast === 1));
        const bridgePresence = inventory && action === "presence-bridge" &&
          mailboxId(body?.mailbox) && body.mailbox !== control &&
          body.account !== transitNetwork(this.config)?.id;
        const mail =
          ["read", "deposit"].includes(action) &&
          (inventory
            ? body?.mailbox !== control
            : tags.includes("mail/" + body?.mailbox));
        if (
          !Number.isSafeInteger(id) ||
          id < 1 ||
          !(
            challenge ||
            lookup ||
            bridgePresence ||
            mail ||
            (checks.phoneSocketAction(action) &&
              tags.includes("phone") &&
              tags.includes("mail/" + body?.mailbox))
          ) ||
          !validId(body?.account) ||
          !validId(body.device) ||
          !validId(body.mailbox) ||
          !tags.includes("account/" + body.account) ||
          !tags.includes("device/" + body.device) ||
          !admittedPartition(this.config,body.account) ||
          text(message).length > limit
        )
          return socket.close(1008, "Invalid scope");
        let [status, value] = await this.handle(action, body, inventory ? "inventory" : "mail", null, null, null,
          !inventory && action === "presence" ? socket : null);
        if (challenge && status === 200)
          value.signature = await officeSignature(this.config, body.client);
        if (action === "live" && status === 202)
          [status, value] = await this.forwardLive(socket, body);
        await signReply(checks, this.config, action, body, status, value);
        if (socket.readyState === 1)
          this.sendSocket(socket, JSON.stringify({ id, status, value }));
      } catch (error) {
        if (storageExhausted(error)) return socket.close(1013, "Try again later");
        socket.close(1008, "Invalid request");
      } finally {
        this.busy.delete(socket);
      }
    }
    forwardLive(socket, body) {
      const { account, device, mailbox, nonce, signature, packet } = body;
      const now = Date.now();
      if (socket.readyState !== 1) return [403, {}];
      let frame;
      try {
        frame = JSON.parse(packet);
      } catch {
        return [400, {}];
      }
      if (
        !checks.liveVisitAllowed(device, frame, now) ||
        Object.keys(frame).length !== 4
      )
        return [400, {}];
      if (frame.turn === true)
        return turnReply(this.config, device, nonce, frame, now);
      if ([true, "offer", "answer"].includes(frame.listen) && frame.sealed === undefined) {
        // Only an explicit offer window exposes its signed visit, and only
        // to the selected device registering the reciprocal answer permit.
        let invitation;
        if (frame.listen === "answer") {
          for (const target of this.ctx.getWebSockets("device/" + frame.peer)) {
            const waiting = this.live.get(target);
            if (
              target.readyState === 1 &&
              waiting &&
              waiting.peer === device &&
              waiting.account === account &&
              waiting.mailbox === mailbox &&
              checks.livePermitMatches(true, waiting, frame, now)
            ) {
              invitation = waiting.invitation;
              break;
            }
          }
          if (!invitation) return [409, {}];
        }
        for (const previous of this.ctx.getWebSockets("device/" + device)) {
          const prior = this.live.get(previous);
          if (
            prior && checks.replaceLivePermit(
              previous === socket,
              prior.account === account && prior.mailbox === mailbox && prior.peer === frame.peer,
              prior.visit === frame.visit, !!prior.invitation, frame.listen === "offer",
            )
          )
            this.live.delete(previous);
        }
        this.live.set(socket, {
          invitation: frame.listen === "offer"
            ? { account, device, mailbox, nonce, signature, packet }
            : undefined,
          account,
          mailbox,
          visit: frame.visit,
          peer: frame.peer,
          expires: frame.expires,
        });
        return [200, { listening: true, invitation }];
      }
      if (
        frame.listen !== undefined ||
        typeof frame.sealed !== "string" ||
        !checks.liveSealedAllowed(frame.sealed)
      )
        return [400, {}];
      for (const target of this.ctx.getWebSockets("device/" + frame.peer)) {
        const permit = this.live.get(target);
        if (
          target.readyState !== 1 ||
          permit?.peer !== device ||
          permit.account !== account ||
          permit.mailbox !== mailbox ||
          !checks.livePermitMatches(false, permit, frame, now)
        )
          continue;
        // Consume before send. No retry or fallback after an ambiguous handoff.
        this.live.delete(target);
        try {
          this.sendSocket(
            target,
            JSON.stringify({
              live: { account, device, mailbox, nonce, signature, packet },
            }),
          );
          return target.readyState === 1
            ? [200, { forwarded: true }]
            : [503, {}];
        } catch {
          return [503, {}];
        }
      }
      return [409, {}];
    }
    webSocketClose(socket) {
      this.live.delete(socket);
      this.viewers.delete(socket);
      socket.close(1000);
    }
    bridge(b) {
      const network = transitNetwork(this.config);
      if (network && b.account === network.id) return network.members.includes(b.device);
      return (
        this.sql
          .exec("SELECT 1 FROM account_bridges WHERE device=?", b.device)
          .toArray().length > 0
      );
    }
    accountAccess(b) {
      return this.sql
        .exec(
          "SELECT 1 FROM account_access WHERE NOT EXISTS (SELECT 1 FROM revoked WHERE device=?)",
          b.device,
        )
        .toArray().length === 1;
    }
    writer(b) {
      return checks.publicWriter(
        this.bridge(b),
        this.sql.exec("SELECT 1 FROM bridges WHERE device=? AND mailbox=?", b.device, b.mailbox)
          .toArray().length > 0,
        this.accountAccess(b),
      );
    }
    retirePhones({ device, mailbox }) {
      for (const socket of this.ctx.getWebSockets(mailbox ? "mail/" + mailbox : "device/" + device)) {
        const tags = this.ctx.getTags(socket);
        if (!tags.includes("phone") || (device && !tags.includes("device/" + device))) continue;
        this.live.delete(socket);
        socket.close(1008, "Reauthorize");
      }
    }
    invalidateRoutes(mailbox, kind = "changed", origin, priorityMailbox) {
      for (const socket of this.ctx.getWebSockets("inventory")) {
        try {
          const tags = this.ctx.getTags(socket);
          const network = transitNetwork(this.config);
          if (network && tags.includes("account/" + network.id) &&
              !network.members.some(device => tags.includes("device/" + device))) {
            socket.close(1008,"Reauthorize");
            continue;
          }
          if (origin && tags.includes("device/" + origin)) continue;
          const directional = tags.includes("directional");
          const target = mailbox ?? (directional ? priorityMailbox : undefined);
          const hint = directional && mailbox ? kind : "changed";
          this.sendSocket(socket, target ? hint + "/" + target : "changed");
        } catch {
          /* reconnect replays the inventory */
        }
      }
    }
    directorySources(pins) {
      return new Set(pins.devices.filter(device => this.bridge({ device })));
    }
    directorySockets(source, sources) {
      const active = new Map();
      for (const socket of this.ctx.getWebSockets("directory-v3")) {
        const tags = this.ctx.getTags(socket);
        if (socket.readyState !== 1 || !tags.includes("inventory") ||
            !tags.includes("account/" + source)) continue;
        for (const id of sources)
          if (tags.includes("device/" + id)) active.set(id, socket);
      }
      return active;
    }
    notifyPublishers(sockets) {
      for (const socket of sockets.values()) {
        try { this.sendSocket(socket, "directory/refresh"); } catch { /* reconnect catches up */ }
      }
    }
    // Internal RPC only. No public endpoint can choose a source or send an
    // unverified device record into another account's directory.
    deliverParticipants({owner,device,end,page}) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT || !directoryPins(this.config) ||
          end <= Date.now()/1000 || !this.accountAccess({device}) ||
          !(this.config.ACCOUNT_KEYS ?? "").split(",").includes(owner)) return;
      for (const socket of this.ctx.getWebSockets("device/" + device)) {
        const sub = this.viewers.get(socket);
        if (!sub || sub.id !== page.id || sub.end <= Date.now()/1000 ||
            socket.readyState !== 1 || !this.ctx.getTags(socket).includes("account/" + owner) ||
            this.writer({device,mailbox:sub.mailbox}) !== "AccountPhone") continue;
        try { this.sendSocket(socket, JSON.stringify({participants:page})); }
        catch { this.viewers.delete(socket); }
      }
    }
    notifyViewers(pins) {
      const pending = this.broadcasts.changes(this.directorySources(pins));
      if (!pending.length) return;
      const run = async () => {
        while (pending.length) {
          const update = pending.pop();
          try {
            const target = update.owner === pins.source ? this : this.config.MAIL.getByName(update.owner);
            await target.deliverParticipants(update);
          } catch { /* The next signed renewal reconciles any skipped version. */ }
        }
      };
      const work = Promise.all(Array.from({length:Math.min(4,pending.length)},run));
      this.ctx.waitUntil?.(work);
    }
    localAnnouncement(account, device, peer, watch) {
      const pins = directoryPins(this.config);
      if (this.config.OFFICE_MIGRATION_ACCOUNT || !pins ||
          !(this.config.ACCOUNT_KEYS ?? "").split(",").includes(account) ||
          (this.config.MAIL.idFromName && !this.ctx.id.equals(this.config.MAIL.idFromName(pins.source))))
        return;
      if (!peer) return this.broadcasts.withdraw(account, device);
      if (this.sql.exec("SELECT 1 FROM settings LIMIT 1").toArray().length) return;
      if (this.broadcasts.register(account, device, peer)) {
        this.notifyPublishers(this.directorySockets(pins.source, this.directorySources(pins)));
        this.notifyViewers(pins);
      }
      if (watch) return this.queryParticipants(pins.source,watch.data,watch.stream);
    }
    async updateAnnouncement(account, device, peer, watch) {
      const pins = directoryPins(this.config);
      if (!pins) return;
      try {
        const target = account === pins.source ? this : this.config.MAIL.getByName(pins.source);
        return await target.localAnnouncement(account, device, peer, watch);
      } catch {
        // Optional presence recovers at the next renewal. A missing reply
        // must not invalidate an independently committed mailbox operation.
      }
    }
    queryParticipants(source, data, stream) {
      const pins = directoryPins(this.config);
      if (this.config.OFFICE_MIGRATION_ACCOUNT || !pins || pins.source !== source ||
          (this.config.MAIL.idFromName && !this.ctx.id.equals(this.config.MAIL.idFromName(source))))
        return;
      const sources = this.directorySources(pins);
      const peers = this.broadcasts.read(data, sources);
      const active = this.directorySockets(source, sources);
      const available = peers.length || [...active.values()].some(socket => this.synced.has(socket));
      if (available || active.size || (stream && !this.ctx.getWebSockets("directory-v2").length)) {
        const coverage = available ? "federated" : active.size ? "syncing" : "disconnected";
        if (stream) return {coverage,peers,changes:this.broadcasts.subscribe(data,stream,peers)};
        return available ? {coverage,peers} : {coverage};
      }
      // Compatibility with a fleet that has not enabled publication yet.
      const bridges = new Map();
      for (const socket of this.ctx.getWebSockets("directory-v2")) {
        const tags = this.ctx.getTags(socket);
        const device = pins.devices.find(id => tags.includes("device/" + id));
        if (device && tags.includes("account/" + source) && tags.includes("inventory") &&
            socket.readyState === 1 && this.bridge({device})) bridges.set(device, socket);
      }
      return this.interests.request(data, bridges, (socket, frame) => this.sendSocket(socket, frame));
    }
    async federatedParticipants(owner, data) {
      const pins = directoryPins(this.config);
      if (!pins) return {coverage: "disabled"};
      const target = owner === pins.source ? this : this.config.MAIL.getByName(pins.source);
      return target.queryParticipants(pins.source, data);
    }
    readAvailability(owner, viewer) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT ||
          !validId(owner) || !validId(viewer) || owner === viewer ||
          (this.config.MAIL.idFromName && !this.ctx.id.equals(this.config.MAIL.idFromName(owner))))
        return;
      return this.availability.read(owner, viewer, device =>
        this.writer({device,mailbox:control}) === "AccountPhone");
    }
    transitInventory(id, mailbox) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT || transitNetwork(this.config)?.id !== id)
        throw Error("Transit unavailable");
      return transitRoutes(this.sql,id,mailbox);
    }
    transitPage(id, mailbox, after) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT || transitNetwork(this.config)?.id !== id)
        throw Error("Transit unavailable");
      return transitPage(this.sql,id,mailbox,after,checks);
    }
    transitEcho(id, mailbox, event) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT || transitNetwork(this.config)?.id !== id)
        throw Error("Transit unavailable");
      return transitEcho(this.sql,id,mailbox,event);
    }
    transitChanged(id, mailbox, priorityMailbox) {
      if (transitNetwork(this.config)?.id !== id) throw Error("Transit unavailable");
      this.invalidateRoutes(mailbox, "mail", undefined, priorityMailbox);
    }
    transitConnected(id) {
      const network = transitNetwork(this.config);
      if (!network || network.id !== id) return false;
      return this.ctx.getWebSockets("inventory").some(socket => {
        const tags = this.ctx.getTags(socket);
        return socket.readyState === 1 && tags.includes("account/"+id) &&
          network.members.some(key => tags.includes("device/"+key));
      });
    }
    async #flushTransit(mailbox, priorityMailbox) {
      const wake = this.sql.exec("SELECT ticket FROM transit_wake").toArray()[0];
      if (!wake) return;
      const network = transitNetwork(this.config);
      if (network) {
        try {
          // Keep the broad wake in argument two for older partitions.
          // A directional reader can also prioritize the latest commit.
          await this.config.MAIL.getByName(network.id).transitChanged(network.id, mailbox, priorityMailbox);
        } catch {
          await arm(this.ctx,Date.now()+30000);
          return;
        }
      }
      this.sql.exec("DELETE FROM transit_wake WHERE ticket=?",wake.ticket);
    }
    async handle(action, b, socket = null, requestOrigin = null, forwarded = null, delivery = null, viewer = null) {
      if (this.config.OFFICE_MIGRATION_ACCOUNT) return [503, {}];
      const sql = this.sql;
      const network = transitNetwork(this.config);
      const member = network && b.account === network.id;
      const listedForTransit = network?.accounts.includes(b.account);
      // Only an internal call can supply delivery. Never derive it from an
      // HTTP body or socket frame. The first partition owns the nonce.
      if (delivery && (action !== "deposit" || forwarded || member ||
          !Number.isSafeInteger(delivery.expires) || delivery.expires <= Date.now() ||
          (delivery.peer
            ? delivery.account !== b.account || delivery.peer !== b.device ||
              delivery.expires !== b.expires || !listedForTransit ||
              !peerConfig(this.config)?.peers.some(p => p.key === delivery.peer)
            : await directTarget(this.config, b.account, b.to) !== delivery.account)))
        return [403, {}];
      // Only an internal call from the nonce owner can select the second leg.
      // HTTP and WebSocket dispatch cannot supply this argument.
      if (forwarded && (!member || forwarded.id !== network.id || action !== "deposit"))
        return [403,{}];
      if (member && (!network.members.includes(b.device) ||
          !(action === "challenge" ||
            (action === "presence-bridge" && b.mailbox === control &&
             ['{"subscribe":true}','{"discover":true}'].includes(b.packet)) ||
            (["read","deposit"].includes(action) && b.mailbox !== control))))
        return [403,{}];
      if (action === "disable") {
        this.ctx.storage.transactionSync(() => {
          this.leases.clear(); this.availability.clear(); this.interests.clear(); this.broadcasts.clear(); this.synced = new WeakSet();
          clear(sql);
          withdrawTransit(sql, this.challenges);
          sql.exec("DELETE FROM directory");
          sql.exec("DELETE FROM paired_access");
          sql.exec("DELETE FROM revoked");
          sql.exec("DELETE FROM account_access");
          sql.exec("DELETE FROM routes");
          sql.exec("DELETE FROM account_bridges");
          sql.exec("DELETE FROM bridges");
          sql.exec("DELETE FROM grants");
          this.challenges.invalidate();
          sql.exec("DELETE FROM rate");
          sql.exec("DELETE FROM settings");
          sql.exec("INSERT INTO settings VALUES(1)");
        });
        for (const socket of this.ctx.getWebSockets())
          socket.close(1008, "Disabled");
        await this.updateAnnouncement(b.account);
        return [200, {}];
      }
      if (sql.exec("SELECT 1 FROM settings LIMIT 1").toArray().length)
        return [403, {}];
      // One SQLite owner per allowlisted account. A bridge remains scoped
      // independently and never inherits a phone's account permission.
      if ((action === "grant" || action === "revoke") && b.role === "account") {
        if (b.device !== undefined || b.mailbox !== undefined) return [400, {}];
        if (action === "grant") {
          if (
            sql.exec("SELECT COUNT(*) AS n FROM revoked").one().n >= maximumRows
          )
            return [507, {}];
          sql.exec("INSERT OR IGNORE INTO account_access VALUES(1)");
        } else {
          this.ctx.storage.transactionSync(() => {
            sql.exec("DELETE FROM account_access");
            withdrawTransit(sql, this.challenges);
            this.challenges.invalidate();
            this.leases.clear(); this.availability.clear(); this.interests.clear(); this.broadcasts.clear(); this.synced = new WeakSet();
            pruneAlerts(sql);
          });
          for (const socket of this.ctx.getWebSockets("phone"))
            socket.close(1008, "Reauthorize");
          await this.updateAnnouncement(b.account);
        }
        return [200, {}];
      }
      if (!validId(b.device)) return [400, {}];
      if (action === "grant" && b.role === "account-bridge") {
        if (b.mailbox !== undefined) return [400, {}];
        if (
          sql.exec("SELECT 1 FROM revoked WHERE device=?", b.device).toArray()
            .length
        )
          return [403, {}];
        if (
          !this.bridge(b) &&
          sql.exec("SELECT COUNT(*) AS n FROM account_bridges").one().n >= 4
        )
          return [429, {}];
        this.ctx.storage.transactionSync(() => {
          withdrawTransit(sql, this.challenges, b.device);
          this.challenges.invalidate(entry => entry.device === b.device);
          sql.exec("INSERT OR IGNORE INTO account_bridges VALUES(?)", b.device);
          sql.exec("DELETE FROM alerts WHERE device=?", b.device);
          sql.exec("DELETE FROM ceremony WHERE device=?", b.device);
        });
        this.retirePhones(b);
        return [200, {}];
      }
      if (action === "revoke") {
        this.ctx.storage.transactionSync(() => {
          sql.exec("DELETE FROM directory WHERE device=?", b.device);
          // A revoked certificate must never restore access, even after restart.
          // On exhausting the bounded deny list, suspend delegated admission.
          if (
            sql.exec("SELECT COUNT(*) AS n FROM revoked").one().n >= maximumRows
          ) {
            sql.exec("DELETE FROM paired_access");
            sql.exec("DELETE FROM account_access");
            withdrawTransit(sql, this.challenges);
            this.challenges.invalidate();
          } else sql.exec("INSERT OR IGNORE INTO revoked VALUES(?)", b.device);
          clear(sql, b.device);
          withdrawTransit(sql, this.challenges, b.device);
          sql.exec("DELETE FROM paired_access WHERE bridge=?", b.device);
          pruneAlerts(sql);
          this.leases.clear();
          this.availability.revoke(b.device);
          this.broadcasts.revoke(b.device);
          sql.exec("DELETE FROM account_bridges WHERE device=?", b.device);
          sql.exec("DELETE FROM bridges WHERE device=?", b.device);
          sql.exec("DELETE FROM grants WHERE device=?", b.device);
          this.challenges.invalidate(entry => entry.device === b.device);
          sql.exec("DELETE FROM rate WHERE device=?", b.device);
        });
        for (const socket of this.ctx.getWebSockets("phone"))
          socket.close(1008, "Reauthorize");
        for (const socket of this.ctx.getWebSockets("device/" + b.device))
          socket.close(1008, "Revoked");
        this.invalidateRoutes();
        await this.updateAnnouncement(b.account, b.device);
        return [200, {}];
      }
      if (!mailboxId(b.mailbox)) return [400, {}];
      if (
        b.mailbox === control &&
        (!this.bridge(b) || !["challenge", "presence-bridge"].includes(action))
      )
        return [403, {}];
      if (action === "grant") {
        if (b.role !== "bridge") {
          if (b.role !== "device" || !(await certified(b))) return [403, {}];
          if (sql.exec("SELECT 1 FROM settings LIMIT 1").toArray().length)
            return [403, {}];
        }

        if (sql.exec("SELECT COUNT(*) AS n FROM grants").one().n >= maximumRows)
          return [429, {}];
        if (b.role === "bridge") {
          if (b.acceptPaired === true &&
              sql.exec("SELECT COUNT(*) AS n FROM revoked").one().n >= maximumRows)
            return [507, {}];
          const removed = this.ctx.storage.transactionSync(() => {
            const args = [b.device, b.mailbox];
            let dropped = false;
            if (b.acceptPaired === true) {
              sql.exec("INSERT OR IGNORE INTO paired_access VALUES(?,?)", ...args);
            } else {
              dropped = sql.exec(
                "DELETE FROM paired_access WHERE bridge=? AND mailbox=? RETURNING bridge",
                ...args,
              ).toArray().length > 0;
            }
            sql.exec("INSERT OR IGNORE INTO bridges VALUES(?,?)", ...args);
            sql.exec("INSERT OR IGNORE INTO grants VALUES(?,?)", ...args);
            sql.exec("DELETE FROM alerts WHERE device=? AND mailbox=?", ...args);
            sql.exec("DELETE FROM ceremony WHERE device=? AND mailbox=?", ...args);
            pruneAlerts(sql);
            this.challenges.invalidate(entry => entry.mailbox === b.mailbox &&
              (dropped || entry.device === b.device));
            return dropped;
          });
          this.retirePhones(removed ? { mailbox: b.mailbox } : b);
          return [200, {}];
        }
        sql.exec(
          "INSERT OR IGNORE INTO grants VALUES(?,?)",
          b.device,
          b.mailbox,
        );
        return [200, {}];
      }
      const explicit = () =>
        this.bridge(b) ||
        sql
          .exec(
            "SELECT 1 FROM grants WHERE device=? AND mailbox=?",
            b.device,
            b.mailbox,
          )
          .toArray().length === 1;
      const accountAccess = () => this.accountAccess(b);
      const delegated = () =>
        accountAccess() ||
        sql
          .exec(
            "SELECT 1 FROM paired_access WHERE mailbox=? AND NOT EXISTS (SELECT 1 FROM revoked WHERE device=?) LIMIT 1",
            b.mailbox,
            b.device,
          )
          .toArray().length === 1;
      const recipient = delivery && { account: delivery.account,
        device: delivery.recipient ?? b.to.slice(32), mailbox: b.mailbox };
      const permitted = !!delivery?.peer || ((recipient || (!explicit() && delegated())) && (await certified(b)));
      // Check authority after crypto and again in the storage transaction.
      const allowed = () =>
        recipient ? permitted && this.accountAccess(recipient) && this.writer(recipient) === "AccountPhone" &&
          (!delivery.peer || (delivery.until > Date.now() &&
            transitState(sql,recipient.device,network.id).enabled))
          : socket === "inventory" ? this.bridge(b) : explicit() || (permitted && delegated());
      if (!allowed()) return [403, {}];
      const now = Date.now();
      let registration, observation;
      if (action === "challenge") {
        const writer = this.writer(b);
        const nonce = this.challenges.issue(b, now,
          socket === "inventory" || socket === "mail" ? socket : false);
        if (!nonce) return [429, {}];
        return [
          200,
          {
            nonce,
            socketProof: 1,
            ...(writer === "AccountPhone" && permitted && directoryPins(this.config)
              ? {participantStream:1} : {}),
            ...(socket === "inventory" && !member ? { bridgePresence: 1 } : {}),
            directory: 1,
            ...(permitted && accountAccess() && writer === "AccountPhone" &&
              directAccounts(this.config).includes(b.account) ? { direct: 1 } : {}),
            ...(listedForTransit && permitted && writer === "AccountPhone" ? {transit:1} : {}),
            ...(writer === "AccountPhone" ? { availability: 1, participant: 1, contactNotes: 1 } : {}),
            phoneSocket: Number(checks.publicPhoneWriter(writer)),
            events: 1,
            multi: 1,
            inbox: Number(writer === "AccountPhone"),
            ...(writer === "AccountPhone" && permitted ? { inboxPush: 1 } : {}),
            live: Number(checks.publicPhoneWriter(writer)),
            accountAccess: writer === "AccountPhone",
          },
        ];
      }
      let payload, wire, packet, noteGrant, directoryItem;
      if (
        action === "directory" ||
        action === "mobile" ||
        action === "live" ||
        action === "events"
      ) {
        if (
          typeof b.packet !== "string" ||
          b.packet.length >
            (action === "directory"
              ? 124 * 1024
              : action === "live"
                ? 97 * 1024
                : 16384)
        )
          return [400, {}];
        payload = hex(await digest(text(b.packet)));
        if (action === "directory") {
          try {
            directoryItem = JSON.parse(b.packet);
          } catch {
            return [400, {}];
          }
          noteGrant = permitted || (await certified(b));
        }
      } else if (action === "presence" || action === "presence-bridge") {
        if (typeof b.packet !== "string" || b.packet.length > (action === "presence-bridge" ? 96 * 1024 : 32 * 1024))
          return [400, {}];
        try {
          packet = JSON.parse(b.packet);
          if (!packet || typeof packet !== "object") return [400, {}];
          if (socket === "inventory" && action === "presence-bridge" && b.mailbox !== control &&
              b.packet !== "{}" && !(Object.keys(packet).length === 2 &&
                typeof packet.lease === "string" && packet.result && typeof packet.result === "object"))
            return [400, {}];
          if (action === "presence") {
            const lease = JSON.parse(packet.lease);
            if (
              lease.account !== b.account ||
              lease.device !== b.device ||
              lease.mailbox !== b.mailbox ||
              checks.presenceUpdate(now, lease.expires, undefined, 0) === "Reject" ||
              !(await verify(
                bytes(b.device, 32),
                bytes(packet.signature, 64),
                text("mesh-talk-office-presence-v1\n" + packet.lease),
              ))
            )
              return [403, {}];
            // Only the public watch signed by this account device opts
            // into federation. Never promote a private mailbox lease alone.
            if (directoryPins(this.config) && lease.announce && typeof packet.watch === "string" &&
                /^[a-f0-9]{128}$/.test(packet.watchSignature) && await verify(
                  bytes(b.device, 32), bytes(packet.watchSignature, 64),
                  text("mesh-talk-office-watch-v2\n" + packet.lease + "\n" + packet.watch),
                )) {
              const [through, tags] = JSON.parse(packet.watch);
              if (Number.isSafeInteger(through) && through > now / 1000 &&
                  through <= now / 1000 + 86400 && Array.isArray(tags) && tags.length > 0 &&
                  tags.length <= 64 && tags.every(validId))
                registration = {announce: lease.announce, expires_at_secs: lease.expires};
            }
            // Participant proofs are local to the public account. Never
            // forward them inside the mailbox lease to a LAN bridge.
            let original = b.packet;
            if (packet.observe !== undefined) {
              const {observe,...publicLease} = packet;
              original = JSON.stringify(publicLease);
              if (viewer && registration && validId(observe?.id) &&
                  Number.isSafeInteger(observe.version) && observe.version >= 0 &&
                  JSON.stringify(observe).length <= 24 * 1024) {
                const [through,tags] = JSON.parse(packet.watch);
                const {id,version,...data} = observe;
                observation = {data,stream:{id,version,through,tags,expires:lease.expires}};
              }
            }
            if (original.length > 8192) return [400,{}];
            packet = {
              packet: original,
              expires: lease.expires,
              device: b.device,
            };
          }
          payload = hex(await digest(text(b.packet)));
        } catch {
          return [400, {}];
        }
      } else if (action === "deposit") {
        if (typeof b.event !== "string" || b.event.length > limit - 1024)
          return [400, {}];
        try {
          wire = bytes(b.event, b.event.length / 2);
        } catch {
          return [400, {}];
        }
        payload = hex(await digest(wire));
        if (b.to !== undefined) {
          if (typeof b.to !== "string" || !/^[a-f0-9]{96}$/.test(b.to) || b.expires !== undefined ||
              !permitted || member || forwarded || b.mailbox === control) return [403, {}];
          payload = "direct-v1:" + b.to + ":" + payload;
        }
        if (b.expires !== undefined) {
          if (!Number.isSafeInteger(b.expires) || b.expires <= 0) return [400,{}];
          payload = "until-v1:" + b.expires + ":" + payload;
        }
      } else {
        if (!Number.isSafeInteger(b.after) || b.after < 0) return [400, {}];
        if (b.batch !== undefined) return [400, {}];
        if (b.lifetime !== undefined && b.lifetime !== 1) return [400,{}];
        payload = (b.lifetime === 1 ? "page-v2:" : "page-v1:") + b.after;
      }
      if (
        !validId(b.nonce) ||
        typeof b.signature !== "string" ||
        !/^[a-f0-9]{128}$/.test(b.signature)
      )
        return [403, {}];
      const canonical = checks.officeRequestText(
        action,
        b.account,
        b.device,
        b.mailbox,
        b.nonce,
        payload,
      );
      if (
        !(await verify(
          bytes(b.device, 32),
          bytes(b.signature, 64),
          text(canonical),
        ))
      )
        return [403, {}];
      // Use only the verified signed envelope, including on re-import and
      // direct copies. No request flag or sender timing can mute another row.
      const mailClass = wire && checks.envelopeClass(wire, b.mailbox);
      if (wire && mailClass !== "Normal" && mailClass !== "Quiet")
        return [400, {}];
      // Arm reclamation before admitting new mail, including process replacement
      // immediately after the SQLite commit.
      // Arm before custody. A lost wake retries from a single durable flag.
      const eligible = listedForTransit && !delivery && permitted && this.writer(b) === "AccountPhone" &&
        (action === "deposit" || action === "presence" || action === "directory");
      const policyRequest = eligible && [1,2].includes(directoryItem?.transit);
      const consent = eligible && action !== "directory" && transitState(sql,b.device,network.id);
      const subscribed = consent && consent.enabled;
      const peers = subscribed && wire && b.to ? peerConfig(this.config) : undefined;
      const target = peers && await directTarget(this.config,b.account,b.to);
      const id = wire && hex(wire.subarray(0, 32));
      const deadline = delivery?.expires ?? b.expires;
      // A retained copy already owns its expiry timer. A replay may still
      // repair the other partition, but cannot queue a new local alert.
      // This hint never grants custody. Verify it again in the transaction.
      const localDeposit = wire && (!member || forwarded);
      const held = localDeposit && sql.exec(
        "SELECT expires FROM mail WHERE id=? AND expires>?", id, Date.now(),
      ).toArray()[0];
      const reuseOnly = held && held.expires <= (deadline ?? Number.MAX_SAFE_INTEGER);
      const retireOldest = (this.config.MAIL_OVERFLOW ?? "oldest") === "oldest";
      const retired = now => sql.exec(
        "SELECT 1 FROM mail_retired WHERE id=? AND expires>?", id, now,
      ).toArray().length;
      const goneOnly = localDeposit && !held && retired(Date.now());
      const fullOnly = localDeposit && !held && !retireOldest && this.#pressure?.expires > Date.now() &&
        checks.publicDeposit(now,undefined,this.#pressure,wire.length,"AccountPhone") === "Full";
      const needsAlarm = !reuseOnly && !fullOnly && !goneOnly;
      // The account alarm owns both initial dispatch and recovery. Arm once
      // before the synchronous commit. Never wait for a peer on the caller.
      if (target && needsAlarm)
        await arm(this.ctx, Date.now());
      else if ((policyRequest && directoryItem.enabled === false) || (subscribed && needsAlarm && (wire || !sql.exec(
          "SELECT 1 FROM transit_routes WHERE device=? AND mailbox=? AND expires>?",b.device,b.mailbox,now).toArray().length)))
        await arm(this.ctx,now+30000);
      if (localDeposit && needsAlarm && !target) {
        const alert = mailClass === "Normal" && sql.exec("SELECT 1 FROM alerts WHERE mailbox=? LIMIT 1", b.mailbox)
          .toArray().length;
        const due = Math.min(now + (alert ? 1600 : checks.retentionMs),delivery?.expires ?? b.expires ?? Infinity);
        if (due > now) await arm(this.ctx,due);
      }
      // All checks below and the mutation run in one synchronous storage turn.
      let discovered = false, wakeTransit = false;
      let singleWake;
      const wake = direct => {
        if (direct && !sql.exec("SELECT 1 FROM transit_wake").toArray().length) singleWake = b.mailbox;
        wakeTransit = true;
        sql.exec("INSERT OR REPLACE INTO transit_wake VALUES(1,?)",crypto.randomUUID());
      };
      let notifyDirectory;
      let publishAnnouncement = false;
      let pressure, evicted = 0;
      const answer = this.ctx.storage.transactionSync(() => {
        if (!allowed()) return [403, {}];
        if (!delivery && !forwarded) {
          const status = this.challenges.consume(b, Date.now());
          if (status !== 200) return [status, {}];
        }
        if (((action === "deposit" && b.expires !== undefined && !delivery?.peer) ||
             (action === "read" && b.lifetime === 1)) && checks.publicPhoneWriter(this.writer(b)))
          return [403,{}];
        if (member && !forwarded) return [202,{}];
        if (forwarded && !transitRoutes(sql,forwarded.id,b.mailbox).length) return [403,{}];
        // Classify current grants inside the same transaction as custody.
        const custodyNow = Date.now();
        if (wire && b.expires !== undefined && b.expires <= custodyNow) return [410,{}];
        if (delivery && delivery.expires <= custodyNow) return [410, {}];
        const writer = delivery ? "AccountBridge" : this.writer(b);
        if (wire && b.to !== undefined && !delivery &&
            (!accountAccess() || writer !== "AccountPhone" || explicit())) return [403, {}];
        const publish = subscribed && writer === "AccountPhone" && !explicit();
        if (
          (action === "read" || action === "deposit" ||
            (socket === "inventory" && action === "presence-bridge" && b.mailbox !== control)) &&
          writer === "AccountBridge" && !forwarded && !delivery &&
          !sql.exec(
            "SELECT 1 FROM routes WHERE mailbox=? AND expires>?",
            b.mailbox,
            custodyNow,
          ).toArray().length
        )
          return [403, {}];
        // Returning an HTTP rejection commits transactionSync. Only publish
        // the route once the operation is admitted.
        let publishRoute;
        if (
          (action === "presence" || action === "deposit") &&
          writer === "AccountPhone"
        ) {
          const prior = sql
            .exec("SELECT expires FROM routes WHERE mailbox=?", b.mailbox)
            .toArray()[0];
          let route = checks.phoneRoute(custodyNow, prior?.expires);
          if (route === "CheckCapacity") {
            sql.exec("DELETE FROM routes WHERE expires<=?", custodyNow);
            const active = sql.exec("SELECT COUNT(*) AS n FROM routes").one().n;
            route = checks.phoneRoute(custodyNow, prior?.expires, active);
            if (route !== "Add") return [507, {}];
          }
          if (route === "Add" || route === "Renew")
            publishRoute = () => {
              sql.exec(
                "INSERT OR REPLACE INTO routes VALUES(?,?)",
                b.mailbox,
                custodyNow + checks.retentionMs,
              );
              discovered = route === "Add";
            };
        }
        if (
          action === "directory" ||
          action === "mobile" ||
          action === "live" ||
          action === "events"
        ) {
          if (!checks.publicPhoneWriter(writer)) return [403, {}];
          if (action === "directory") {
            const item = directoryItem;
            if (item?.transit === 1 || item?.transit === 2) {
              if (!eligible || explicit() || writer !== "AccountPhone" || !noteGrant) return [403,{}];
              const result = policy(sql, b, item, network.id, this.challenges);
              if (result[0] === 200 && item.enabled === false) wake();
              return result;
            }
            if (item?.availability === 1 || item?.availability === 2) {
              if (writer !== "AccountPhone" || b.packet.length > 24 * 1024)
                return [403, {}];
              return [202, item];
            }
            if (!checks.directoryEntryAllowed(item?.revision, item?.data)) return [400, {}];
            let source = b.device;
            if (item?.notes !== undefined) {
              if (!noteGrant || writer !== "AccountPhone" || !Array.isArray(item.notes) ||
                  item.notes.length !== 2 || !item.notes.every(v => typeof v === "string"))
                return [403, {}];
              source = checks.notesWriter(BigInt(Math.floor(custodyNow/1000)), b.account, b.device,
                b.mailbox, item.data !== undefined, ...item.notes);
              if (!source || !this.accountAccess({device:source}) ||
                  !this.accountAccess({device:item.notes[0].split("\n")[5]}))
                return [403, {}];
            }
            if (item.data !== undefined) {
              if (
                sql.exec("SELECT COUNT(*) AS n FROM directory").one().n >= checks.directoryMaxRows &&
                !sql
                  .exec(
                    "SELECT 1 FROM directory WHERE device=? AND mailbox=?",
                    b.device,
                    b.mailbox,
                  )
                  .toArray().length
              )
                return [507, {}];
              sql.exec(
                "INSERT INTO directory VALUES(?,?,?,?) ON CONFLICT(device,mailbox) DO UPDATE SET revision=excluded.revision,data=excluded.data WHERE directory.revision<excluded.revision",
                b.device,
                b.mailbox,
                item.revision,
                item.data,
              );
            }
            const row = sql
              .exec(
                "SELECT revision,CASE WHEN revision>? THEN data END AS data FROM directory WHERE device=? AND mailbox=?",
                item.revision,
                source,
                b.mailbox,
              )
              .toArray()[0];
            return [200, row ?? { revision: 0 }];
          }
          return [202, {}];
        }
        if (packet) {
          if (action === "presence-bridge" && packet.broadcast === 1) {
            const pins = directoryPins(this.config);
            if (!pins || pins.source !== b.account || b.mailbox !== control) return [403, {}];
            const sources = this.directorySources(pins);
            const connections = this.directorySockets(b.account, sources);
            const publisher = connections.get(b.device);
            if (!publisher) return [403, {}];
            connections.delete(b.device);
            const page = this.broadcasts.exchange(b.device, sources, packet);
            if (!page) return [400, {}];
            this.synced.add(publisher);
            if (page.changed) notifyDirectory = connections;
            return [200, page.value];
          }
          if (action === "presence-bridge" && packet.directoryTicket !== undefined) {
            const pins = directoryPins(this.config);
            if (!pins || pins.source !== b.account || !pins.devices.includes(b.device) ||
                b.mailbox !== control || !this.bridge(b) || !validId(packet.directoryTicket))
              return [403, {}];
            return [this.interests.accept(b.device, packet.directoryTicket, packet.peers) ? 200 : 409, {}];
          }
          if (action === "presence-bridge" && packet.discover === true) {
            if (!this.bridge(b) || b.mailbox !== control) return [403, {}];
            return [
              200,
              {
                mailboxes: sql
                  .exec(
                    "SELECT mailbox FROM routes WHERE expires>? ORDER BY expires DESC",
                    now,
                  )
                  .toArray()
                  .map((r) => r.mailbox),
                denied: sql
                  .exec("SELECT device FROM revoked")
                  .toArray()
                  .map((r) => r.device),
              },
            ];
          }
          const bridge = !checks.publicPhoneWriter(writer);
          if (bridge !== (action === "presence-bridge")) return [403, {}];
          for (const [id, v] of this.leases)
            if (v.expires * 1000 <= custodyNow) this.leases.delete(id);
          const current = this.leases.get(b.mailbox);
          if (bridge) {
            if (!current) return [200, {}];
            if (
              packet.lease === current.packet &&
              packet.result?.expires === current.expires
            )
              current.result = packet.result;
            return [200, { packet: current.packet }];
          }
          const update = checks.presenceUpdate(
            custodyNow, packet.expires, current?.expires, this.leases.size,
          );
          if (update === "Reject") return [403, {}];
          if (update === "Full") return [429, {}];
          if (
            current?.device === packet.device &&
            current.result?.expires * 1000 > custodyNow
          )
            packet.result = current.result;
          publishRoute?.();
          if (publish &&
              publishTransit(sql,b,network,custodyNow+checks.retentionMs)) wake(true);
          if (update === "Replace") {
            this.leases.set(b.mailbox, packet);
            publishAnnouncement = registration && writer === "AccountPhone";
          }
          return [200, packet.result ?? {}];
        }
        if (!wire) {
          sql.exec("DELETE FROM mail WHERE expires<=?", custodyNow);
          // Cancel a pending alert only when the authenticated reader already
          // advanced through the last committed event.
          sql.exec(
            "UPDATE alerts SET due=NULL,revision=? WHERE mailbox=? AND device=? AND due IS NOT NULL AND attempts>=0 AND NOT EXISTS (SELECT 1 FROM mail WHERE mailbox=? AND cursor>?)",
            crypto.randomUUID(),
            b.mailbox,
            b.device,
            b.mailbox,
            b.after,
          );

          // Read one extra row at most to avoid another empty authenticated poll.
          const rows = sql.exec(
            "SELECT cursor,id,wire,expires FROM mail WHERE mailbox=? AND cursor>? ORDER BY cursor LIMIT ?",
            b.mailbox,
            b.after,
            checks.mailPageScanLimit,
          );
          const items = [];
          let size = 0;
          for (const row of rows) {
            if (!checks.mailPageAllows(items.length, size, row.wire.byteLength))
              return [200, { items, more: true }];
            size += row.wire.byteLength;
            items.push({
              cursor: row.cursor,
              id: row.id,
              event: hex(new Uint8Array(row.wire)),
              ...(b.lifetime === 1 ? {expires:row.expires} : {}),
            });
          }
          return [200, { items, more: false }];
        }
        // An echo identified before this call can only reuse that exact
        // eligible row. A withdrawal or expiry must not turn it into a write.
        if (forwarded?.echo !== undefined &&
            transitEcho(sql,forwarded.id,b.mailbox,id)?.cursor !== forwarded.echo)
          return [403,{}];
        const existing = sql
          .exec("SELECT cursor,expires FROM mail WHERE id=?", id)
          .toArray()[0];
        const decide = (usage) =>
          checks.publicDeposit(custodyNow, existing?.expires, usage, wire.length, writer);
        if (existing && decide() === "Reuse") {
          if (deadline < existing.expires) {
            this.#pressure = undefined;
            sql.exec("UPDATE mail SET expires=? WHERE id=?",deadline,id);
            existing.expires = deadline;
          }
          publishRoute?.();
          return [200, { id, ...existing }];
        }
        // Expiry at the transaction boundary needs a fresh armed attempt.
        if (retired(custodyNow)) return [410, {}];
        if (reuseOnly || goneOnly) return [503, {}];
        if (fullOnly) {
          if (!(this.#pressure?.expires > custodyNow) || decide(this.#pressure) !== "Full")
            return [503, {}];
          pressure = this.#pressure;
          return [507, {}];
        }
        sql.exec("DELETE FROM mail WHERE expires<=?", custodyNow);
        const usage = sql
          .exec(
            "SELECT COUNT(*) AS n, COALESCE(SUM(length(wire)),0) AS bytes, MIN(expires) AS expires FROM mail",
          )
          .one();
        let decision = decide(usage);
        const prefix = retireOldest && decision === "Full" && oldestPrefix(sql, usage, decide);
        if (prefix) decision = prefix.decision;
        if (decision !== "Append" && decision !== "AppendAndNotify") {
          pressure = usage;
          return [507, {}];
        }
        if (publish && !transitCapacity(sql,b,network))
          return [507,{}];
        // Returning an error status commits transactionSync. All refusal paths
        // must precede deletion. A thrown insert rolls back the entire change.
        if (prefix) {
          retirePrefix(sql, prefix.cursor);
          evicted = prefix.count;
        }
        this.#pressure = undefined;
        const receipt = sql
          .exec(
            "INSERT INTO mail(mailbox,id,wire,expires) VALUES(?,?,?,?) RETURNING cursor,expires",
            b.mailbox,
            id,
            wire,
            Math.min(custodyNow + checks.retentionMs,deadline ?? Infinity),
          )
          .one();
        publishRoute?.();
        if (publish && publishTransit(sql,b,network,receipt.expires,receipt.cursor)) {
          wake(true);
          if (target) enqueuePeers(sql,peers,receipt.cursor,b.account,target,b.to.slice(32),custodyNow);
        }
        if (mailClass === "Normal") {
          if (decision === "AppendAndNotify") enqueue(sql, b);
          else if (writer === "AccountBridge")
            enqueueInbox(sql, b, recipient?.device);
        }
        return [201, { id, ...receipt }];
      });
      if (evicted) this.mailEvicted?.(evicted);
      if (pressure) {
        this.#pressure = pressure;
        this.mailFull?.(checks.publicDeposit(now,undefined,{n:pressure.n,bytes:0},wire.length,"AccountPhone") === "Full");
      }
      if (member && !forwarded && answer[0] === 202)
        return routeTransit(this.ctx,this.config,network,action,b,checks);
      if (wire && answer[0] === 201) {
        // A signed account subscription opts into live ciphertext. One query
        // for the actual predecessor, since other mailboxes share the counter.
        // Send from this partition right after its transaction, before waiting
        // for another partition or the transit notification worker. The route
        // class is server-derived, contains no principal and grants no access.
        const ingress = delivery ? "direct" : forwarded ? "transit" :
          this.writer(b) === "AccountBridge" ? "bridge" : "local";
        let frame;
        for (const socket of this.ctx.getWebSockets("push-inbox")) {
          const tags = this.ctx.getTags(socket);
          const device = tags.find(tag => tag.startsWith("device/"))?.slice(7);
          if (!device || device === b.device || socket.readyState !== 1 ||
              this.writer({device, mailbox: b.mailbox}) !== "AccountPhone") continue;
          try {
            const { id, cursor, expires } = answer[1];
            if (wire.byteLength > 16 * 1024 || expires <= Date.now()) {
              this.sendSocket(socket, "inbox/" + b.mailbox);
              continue;
            }
            if (!frame) {
              const after = sql.exec(
                "SELECT cursor FROM mail WHERE mailbox=? AND cursor<? ORDER BY cursor DESC LIMIT 1",
                b.mailbox, cursor,
              ).toArray()[0]?.cursor ?? 0;
              frame = JSON.stringify({ push: {
                mailbox: b.mailbox, after, cursor, expires, id, ingress, event: hex(wire),
              } });
            }
            this.sendSocket(socket, frame);
          } catch {
            // Reconnect reconciles the durable mailbox after a failed write.
            socket.close(1011, "Resume inbox");
          }
        }
      }
      if (wakeTransit && !wire) await this.#flushTransit(singleWake);
      // Only a colocated inventory can supply a synchronous routing hint.
      // Never add a cross-object request to a foreground lease renewal.
      if (eligible && action === "presence" && answer[0] === 200 && (this.ctx.localTransitReady || this.config.OFFICE_FEDERATION)) {
        answer[1] = {
          ...answer[1],
          ...(this.ctx.localTransitReady ? {forwarding:subscribed && this.ctx.localTransitReady(network.id)} : {}),
          ...(this.config.OFFICE_FEDERATION ? {peerRouteMs:this.peerRoutes.hint(peerConfig(this.config),b,consent)} : {}),
        };
      }
      if (policyRequest && answer[0] === 200 && answer[1].network === network.id) {
        try {
          answer[1].connected = await this.config.MAIL.getByName(network.id).transitConnected(network.id);
        } catch { /* Policy remains authoritative while notification transport recovers. */ }
        if (!allowed() || this.writer(b) !== "AccountPhone") return [403,{}];
      }
      if (notifyDirectory) {
        this.notifyPublishers(notifyDirectory);
        this.notifyViewers(directoryPins(this.config));
      }
      if (publishAnnouncement) {
        let published = false;
        if (observation && allowed() && viewer.readyState === 1) {
          const {stream,data} = observation;
          const active = () => allowed() && viewer.readyState === 1 &&
            this.writer(b) === "AccountPhone" && this.leases.get(b.mailbox) === packet;
          const [status,result] = await this.availability.exchange(this.config,b,data,active,
            verified => {
              published = true;
              return this.updateAnnouncement(b.account,b.device,registration,{data:verified,stream});
            },stream);
          if (status === 200 && active() && result.changes) {
            this.viewers.set(viewer,{id:stream.id,end:stream.expires,mailbox:b.mailbox});
            answer[1] = {...answer[1],observation:result};
          }
        }
        if (!published) await this.updateAnnouncement(b.account, b.device, registration);
        if (!allowed() || this.writer(b) !== "AccountPhone") {
          await this.updateAnnouncement(b.account, b.device);
          return [403, {}];
        }
      }
      if (
        answer[0] < 300 &&
        (discovered ||
          ((answer[0] === 201 || action === "presence") &&
            accountAccess() &&
            sql
              .exec(
                "SELECT 1 FROM routes WHERE mailbox=? AND expires>?",
                b.mailbox,
                now,
              )
              .toArray().length))
      )
        this.invalidateRoutes(
          b.mailbox,
          discovered ? "changed" : action === "presence" ? "presence" : "mail",
          b.device,
        );
      if (action === "directory" && answer[0] === 202) {
        if (!(await certified(b))) return [403, {}];
        return this.availability.exchange(this.config,b,answer[1],
          () => allowed() && this.writer(b) === "AccountPhone",
          data => this.federatedParticipants(b.account, data));
      }
      if (action === "mobile" && answer[0] === 202) {
        let data;
        try {
          data = JSON.parse(b.packet);
        } catch {
          return [400, {}];
        }
        if (!data || typeof data !== "object") return [400, {}];
        return mobile(this.ctx, this.config, b, data,
          () => allowed() && checks.publicPhoneWriter(this.writer(b)), checks, requestOrigin,
          () => permitted && !explicit() && accountAccess() && this.writer(b) === "AccountPhone");
      }
      if (answer[0] === 201 || (action === "presence" && answer[0] === 200)) {
        for (const socket of this.ctx.getWebSockets("mail/" + b.mailbox)) {
          if (
            socket.readyState !== 1 ||
            this.ctx.getTags(socket).includes("push-inbox") ||
            (action === "presence" &&
              this.ctx.getTags(socket).includes("phone")) ||
            this.ctx.getTags(socket).includes("device/" + b.device)
          )
            continue;
          try {
            const index = this.ctx
              .getTags(socket)
              .find(
                (tag) =>
                  tag.startsWith("slot/") && tag.endsWith("/" + b.mailbox),
              )
              ?.split("/")[1];
            const presence =
              action === "presence" &&
              this.ctx.getTags(socket).includes("presence-hints");
            this.sendSocket(
              socket,
              presence
                ? "presence"
                : index > 0
                  ? "changed/" + index
                  : "changed",
            );
          } catch {
            /* Reconnect drains committed mail. */
          }
        }
      }
      if (wire && answer[0] === 201) {
        // Each object owns one account. An inbox hint conveys no mail or read authority.
        for (const socket of this.ctx.getWebSockets("inbox")) {
          const tags = this.ctx.getTags(socket);
          const device = tags.find(tag => tag.startsWith("device/"))?.slice(7);
          if (!device || device === b.device || socket.readyState !== 1 ||
              tags.includes("mail/" + b.mailbox) ||
              this.writer({device, mailbox: b.mailbox}) !== "AccountPhone") continue;
          try {
            this.sendSocket(socket, "inbox/" + b.mailbox);
          } catch {
            // Do not fail a committed deposit on a disconnected reader.
          }
        }
      }
      // A local commit must wake its readers even when a direct copy stalls
      // or returns 503. A duplicate reuses custody and won't notify them again.
      // Claim the matching transit ticket before yielding to another request.
      if (wire && answer[0] < 300) {
        const copy = async () => {
          if (delivery || !b.to) return;
          const target = await directTarget(this.config, b.account, b.to);
          if (target && allowed() && accountAccess() && !explicit()) {
            const [status] = await this.config.MAIL.getByName(target).handle(
              action, b, false, null, null, { account: target, expires: answer[1].expires });
            return status;
          }
        };
        const due = answer[0] === 201
          ? sql.exec("SELECT MIN(due) AS due FROM alerts").one().due
          : null;
        const [status] = await Promise.all([
          copy(),
          wakeTransit && this.#flushTransit(singleWake, singleWake ? undefined : b.mailbox),
          answer[0] === 201 && arm(this.ctx, Math.min(answer[1].expires, due ?? Infinity)),
        ]);
        if (status === 410) return [410, {}];
        if (status >= 500) return [503, {}];
      }
      return answer;
    }
    async alarm() {
      const migrating = this.config.OFFICE_MIGRATION_ACCOUNT;
      // Alarms are scheduled per account. Other accounts keep their expiry
      // and push deadlines while public ingress is paused for the handoff.
      if (
        migrating &&
        (!this.ctx.id ||
          this.ctx.id.equals(this.config.MAIL.idFromName(migrating)))
      )
        return;
      const now = Date.now();
      this.sql.exec("DELETE FROM mail WHERE expires<=?", now);
      this.sql.exec("DELETE FROM mail_retired WHERE expires<=?", now);
      expireTransit(this.sql,now);
      await this.#flushTransit();
      await drain(this.ctx, this.config, checks);
      await drainPeers(this.ctx, this.config, checks, this.peerRoutes);
      await this.#armStoredWork();
    }
    async #armStoredWork() {
      const next = this.sql
        .exec(
          "SELECT MIN(expires) AS due FROM (SELECT MIN(expires) AS expires FROM mail UNION ALL SELECT MIN(expires) FROM mail_retired UNION ALL SELECT MIN(due) FROM alerts UNION ALL SELECT MIN(expires) FROM transit_order UNION ALL SELECT MIN(due) FROM office_peer_queue)",
        )
        .one().due;
      if (next === null) return;
      const now = Date.now();
      const ready = next <= now && this.sql.exec(
        "SELECT 1 FROM office_peer_queue WHERE due<=? LIMIT 1",now).toArray().length;
      await arm(this.ctx, ready ? now : Math.max(now + 200, next));
    }
  };
}
