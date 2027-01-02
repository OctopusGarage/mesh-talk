// One hop between independently pinned public offices. Only an opted-in
// original deposit may enqueue work. Imported mail never becomes an export.
import { bytes, digest, hex, join, text, verify, verifyCustodySignature } from "../../packages/web-protocol/envelope.js";
import { officeSigningKey, signOfficeMessage } from "./office-snapshot.mjs";
import { directAccounts, transitEcho, transitNetwork } from "./transit.mjs";

const key = value => typeof value === "string" && /^[0-9a-f]{64}$/.test(value);
const signature = value => typeof value === "string" && /^[0-9a-f]{128}$/.test(value);
export function peerConfig(env) {
  if (!env.OFFICE_FEDERATION) return;
  const { self, peers } = JSON.parse(env.OFFICE_FEDERATION);
  if (!key(self) || !Array.isArray(peers) || !peers.length || peers.length > 4 ||
      new Set([self, ...peers.map(p => p.key)]).size !== peers.length + 1 ||
      new Set(peers.map(p => p.url)).size !== peers.length ||
      peers.some(p => !key(p.key) || !p.url.startsWith("https://") ||
        new URL(p.url).origin !== p.url)) throw Error("Invalid office federation");
  return { self, peers };
}

export function setupPeers(sql) {
  // At most four tickets per retained source envelope. The original row
  // owns the bytes and the deadline, including under pressure eviction.
  sql.exec(`CREATE TABLE IF NOT EXISTS office_peer_queue(
    cursor INTEGER, peer TEXT, sender TEXT, target TEXT, recipient TEXT, due INTEGER, attempts INTEGER,
    PRIMARY KEY(cursor,peer));
    CREATE INDEX IF NOT EXISTS office_peer_due ON office_peer_queue(due);
    CREATE TRIGGER IF NOT EXISTS office_peer_retire AFTER DELETE ON mail
      BEGIN DELETE FROM office_peer_queue WHERE cursor=OLD.cursor; END;`);
}

export function enqueuePeers(sql, config, cursor, sender, target, recipient, now) {
  for (const { key } of config.peers)
    sql.exec("INSERT INTO office_peer_queue VALUES(?,?,?,?,?,?,0)",cursor,key,sender,target,recipient,now);
}

// Bind the destination office and exact recipient into the signed deposit
// nonce, in a domain distinct from device challenges and LAN transit.
async function nonce(self, recipient, until) {
  return hex(await digest(text(["mesh-talk-office-peer-v1", self, recipient, until].join("\n"))));
}
const proof = (checks, b, hash) => checks.officeRequestText("deposit", b.account, b.device,
  b.mailbox, b.nonce, "until-v1:" + b.expires + ":" + hash);

export async function receivePeer(env, checks, packet) {
  const config = peerConfig(env);
  const now = Date.now();
  const { account, device, mailbox, event, expires, until, recipient } = packet ?? {};
  if (!config?.peers.some(p => p.key === device) || !key(recipient) ||
      !directAccounts(env).includes(account) || !transitNetwork(env)?.accounts.includes(account) ||
      !key(mailbox) || !mailbox.startsWith("4d544633") || mailbox === "4d544633"+"00".repeat(28) ||
      !signature(packet.signature) || !Number.isSafeInteger(until) || until <= now || until > now+90000 ||
      !Number.isSafeInteger(expires) || expires <= now || expires > now+checks.retentionMs+30000 ||
      typeof event !== "string" || event.length > 130048 || event.length % 2 || !/^[a-f0-9]+$/.test(event))
    return;
  const b = { account, device, mailbox, event, expires, nonce: await nonce(config.self, recipient, until),
    signature: packet.signature };
  const hash = hex(await digest(bytes(event, event.length / 2)));
  if (!await verify(bytes(device,32), bytes(b.signature,64), text(proof(checks,b,hash)))) return;
  return { b, delivery: { account, expires, peer: device, recipient, until } };
}

// A compact frame is a single, bounded JSON line and the original bytes.
// Expand only at ingress so both wire versions share all signature checks.
export function decodePeerFrame(frame) {
  const split = frame.indexOf(10);
  if (split <= 0 || split > 1024 || frame.length <= split+1 || frame.length-split-1 > 65024)
    throw Error("Invalid federation frame");
  const meta = JSON.parse(new TextDecoder("utf-8",{fatal:true}).decode(frame.subarray(0,split)));
  if (!meta || typeof meta !== "object" || Array.isArray(meta) || "event" in meta)
    throw Error("Invalid federation header");
  return {...meta, event:hex(frame.subarray(split+1))};
}

async function post(peer, action, body, signal, wire) {
  const reply = await fetch(peer.url + "/v1/" + action, {
    // Workers and Node both support manual redirects. Never follow a
    // redirect with the signed packet or accept a 3xx as a receipt.
    method: "POST", redirect: "manual", credentials: "omit", signal,
    headers: { "Content-Type": wire ? "application/octet-stream" : "application/json" },
    body: wire ? join(text(JSON.stringify(body)+"\n"),wire) : JSON.stringify(body),
  });
  if (!reply.ok) {
    await reply.body?.cancel();
    return { status: reply.status };
  }
  const reader = reply.body.getReader();
  let data = "";
  const decoder = new TextDecoder();
  for (;;) {
    const { value, done } = await reader.read();
    if (done) break;
    if (data.length + value.length > 4096) {
      await reader.cancel();
      throw Error("Oversized office reply");
    }
    data += decoder.decode(value);
  }
  return { status: reply.status, data: JSON.parse(data) };
}

// Challenges are one-use. Keep only the verified destination and negotiated
// format, never a nonce, a pending fetch, an AbortSignal or permission to send.
async function identify(peer, signal) {
  const client = hex(crypto.getRandomValues(new Uint8Array(32)));
  const {data} = await post(peer, "identity", {client, federate:2}, signal);
  if (!signature(data?.signature) || !await verify(bytes(peer.key,32),bytes(data.signature,64),
    text("mesh-talk-public-office-identity-v1\n"+client))) throw Error("Unverified office");
  return data.federate === 2;
}

// Per-account, in-memory evidence. A cold start forgets it. This is a
// hint for the same device and conversation, never permission or presence.
export class PeerRoutes {
  #recent = new Map();
  #identities = new Map();

  identity(config, peer, retry) {
    const signal = AbortSignal.timeout(6000);
    const prior = this.#identities.get(peer.key);
    const now = Date.now();
    if (!retry && prior?.self === config.self && prior.url === peer.url &&
        now >= prior.checked && now - prior.checked < 60000)
      return {signal, compact:true, reused:true};
    this.#identities.delete(peer.key);
    return {signal, compact:identify(peer,signal), checked:now, url:peer.url, self:config.self};
  }

  // Settle the entire page before admitting a warm destination. A later
  // success in this page must not mask a failed sibling. No sliding expiry.
  settle(key, identity) {
    if (identity.failed) this.#identities.delete(key);
    else if (!identity.reused && identity.confirmed && identity.binary) {
      if (this.#identities.size >= 4)
        this.#identities.delete(this.#identities.keys().next().value);
      const {self,url,checked} = identity;
      this.#identities.set(key,{self,url,checked});
    }
  }

  record(row, confirmed) {
    const id = row.device + row.mailbox + row.peer;
    const prior = this.#recent.get(id);
    if (prior && prior.cursor > row.cursor) return;
    this.#recent.delete(id);
    if (this.#recent.size >= 256) this.#recent.delete(this.#recent.keys().next().value);
    this.#recent.set(id, {
      cursor:row.cursor, revision:row.revision, confirmed,
      until:Math.min(row.expires, Date.now() + (confirmed ? 60000 : 15000)),
    });
  }

  hint(config, b, state) {
    if (!state.enabled || !config) return 0;
    const now = Date.now();
    let result = 0;
    for (const peer of config.peers) {
      const item = this.#recent.get(b.device + b.mailbox + peer.key);
      if (!item || item.revision !== state.revision || item.until <= now) continue;
      if (item.confirmed) result = Math.max(result, Math.min(15000, item.until - now));
      else if (result <= 0) result = Math.min(result, Math.max(-15000, now - item.until));
    }
    return result;
  }
}

async function send(sql, env, checks, row, config, identities, routes, retry) {
  const peer = config?.peers.find(p => p.key === row.peer);
  const network = transitNetwork(env);
  const current = () => {
    if (!peer || !network?.accounts.includes(row.sender) || !directAccounts(env).includes(row.sender) ||
        !network.accounts.includes(row.target) || !directAccounts(env).includes(row.target)) return false;
    const live = transitEcho(sql, network.id, row.mailbox, row.id);
    if (live?.cursor !== row.cursor) return false;
    // A bridge replay can shorten custody without replacing the cursor.
    row.expires = live.expires;
    return true;
  };
  if (!current()) return "retired";
  let identity = identities.get(peer.key);
  if (!identity) {
    identity = routes.identity(config, peer, retry);
    identities.set(peer.key, identity);
  }
  const compact = await identity.compact;
  identity.binary = compact;
  if (!current()) return "retired";
  const until = Date.now()+60000;
  const b = {account:row.target, device:config.self, mailbox:row.mailbox, expires:row.expires,
    recipient:row.recipient, until, nonce:await nonce(peer.key,row.recipient,until)};
  const wire = new Uint8Array(row.wire);
  const hash = hex(await digest(wire));
  b.signature = await signOfficeMessage(await officeSigningKey(env),proof(checks,b,hash));
  // No async gap between the final consent check and the outbound request.
  if (!current()) return "retired";
  // Keep the ticket for a fresh proof if the deadline changed during signing.
  if (row.expires !== b.expires) return false;
  const {status, data: ack} = await post(peer, "federate",
    compact ? b : {...b,event:hex(wire)}, identity.signal, compact ? wire : undefined);
  // A rolling downgrade may no longer accept compact frames. Renegotiate
  // once on the ordinary retry before treating an invalid frame as final.
  if (status === 400 && identity.reused) return false;
  if ([400,403,410].includes(status)) return "refused";
  return (status === 200 || status === 201) && ack?.id === row.id && signature(ack.signature) &&
    ack.expires <= row.expires && ack.expires > Date.now() &&
    await verifyCustodySignature(bytes(peer.key,32),bytes(ack.signature,64),
      row.target,row.mailbox,row.id,ack.cursor,ack.expires);
}

// One bounded page per existing alarm. A crash leaves a due ticket, and
// the target reuses its original cursor and custody deadline on replay.
export async function drainPeers(ctx, env, checks, routes) {
  const sql = ctx.storage.sql;
  const due = sql.exec(`SELECT q.*,m.mailbox,m.id,m.expires,m.wire,t.device,t.revision
    FROM office_peer_queue q JOIN mail m USING(cursor) LEFT JOIN transit_mail t USING(cursor)
    WHERE q.due<=? ORDER BY q.due LIMIT 4`, Date.now()).toArray();
  if (!due.length) return;

  const config = peerConfig(env);
  const identities = new Map();
  const retries = new Set(due.filter(row => row.attempts > 0).map(row => row.peer));
  await Promise.all(due.map(async row => {
    let done = false;
    try {
      done = await send(sql,env,checks,row,config,identities,routes,retries.has(row.peer));
    } catch { /* Keep the ticket for retry. */ }
    const identity = identities.get(row.peer);
    if (identity && done !== "retired") {
      if (done === true) identity.confirmed = true;
      else identity.failed = true;
    }
    if (row.device && done !== "retired") routes.record(row,done === true);
    if (done) sql.exec("DELETE FROM office_peer_queue WHERE cursor=? AND peer=?",row.cursor,row.peer);
    else sql.exec("UPDATE office_peer_queue SET due=?,attempts=attempts+1 WHERE cursor=? AND peer=?",
      Math.min(row.expires,Date.now()+Math.min(3600000,5000*2**Math.min(10,row.attempts))),row.cursor,row.peer);
  }));
  for (const [key, identity] of identities) routes.settle(key,identity);
}
