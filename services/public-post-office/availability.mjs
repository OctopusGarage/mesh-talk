import { hex } from "../../packages/web-protocol/envelope.js";

const seconds = () => BigInt(Math.floor(Date.now() / 1000));
const renewalSeconds = 7;

// A directory hit covers only the current viewer and turn. Never suppress a
// lookup based on overall coverage, a missing record, or an expiring device.
// The carrier returns only verified rows which fit the actual response page.
function publicAccounts(page) {
  const covered = new Set();
  if (page?.coverage === "federated") {
    const now = Number(seconds());
    for (const peer of page.peers ?? []) {
      const key = peer.announce?.account_cert?.account_ed25519_pub;
      if (key?.length === 32 && Number.isSafeInteger(peer.expires_at_secs) &&
          peer.expires_at_secs > now + renewalSeconds && peer.expires_at_secs <= now + 15)
        covered.add(hex(Uint8Array.from(key)));
    }
  }
  return covered;
}

// One ephemeral publisher set per admitted account. Reciprocal proofs always
// come from the current publisher, independently of the public directory.
export class Availability {
  #devices = new Map();
  #routing;
  #checks;
  constructor(checks) {
    this.#checks = checks;
  }
  revoke(device) {
    this.#devices.delete(device);
  }
  clear() {
    this.#devices.clear();
    this.#routing = undefined;
  }
  #prune(now) {
    for (const [device, entry] of this.#devices)
      if (entry.expires <= now) this.#devices.delete(device);
  }
  read(owner, viewer, allowed) {
    this.#prune(seconds());
    let best;
    for (const [device, entry] of this.#devices) {
      if (entry.owner !== owner || !allowed(device)) continue;
      const tag = (
        entry.participant
          ? this.#checks.participantReference
          : this.#checks.reference
      )(owner, viewer, entry.through);
      const grant = entry.grants.get(tag);
      if (!grant?.[1].includes("p") || (best && best.expires >= entry.expires))
        continue;
      best = {
        expires: entry.expires,
        lease: entry.lease,
        signature: entry.signature,
        grant,
      };
    }
    return (
      best && {
        lease: best.lease,
        signature: best.signature,
        grant: best.grant,
      }
    );
  }
  async exchange(env, { account, device }, data, allowed, federated, stream) {
    const now = seconds();
    this.#prune(now);
    const { lease, signature } = data;
    const previous = this.#devices.get(device);
    // A compact renewal can reuse only this authenticated device's still
    // live grant set. Eviction or replacement requires a new full snapshot.
    const resume = stream && data.grants === undefined;
    if (resume && (!previous?.participant || previous.stream !== stream.id))
      return [409, {}];
    const grants = resume ? [...previous.grants.values()] : data.grants;
    const participant = data.availability === 2;
    if (
      typeof lease !== "string" ||
      typeof signature !== "string" ||
      !Array.isArray(grants) ||
      grants.length > 64 ||
      !this.#checks.lease(now, lease, signature)
    )
      return [403, {}];
    const [, owner, writer, generation, end, session, sequence, until] =
      lease.split("\n");
    if (owner !== account || writer !== device || !allowed()) return [403, {}];
    const through = BigInt(end),
      expires = BigInt(until);
    if (stream && (!participant || stream.through !== Number(through) ||
        grants.length !== stream.tags.length ||
        grants.some((grant,i) => grant?.[0] !== stream.tags[i]) ||
        (resume && (previous.session !== session || previous.through !== through ||
                    previous.generation !== BigInt(generation))))) return [403, {}];
    if (
      previous &&
      ((previous.participant === participant &&
        previous.generation > BigInt(generation)) ||
        (previous.session === session &&
          previous.sequence >= BigInt(sequence)) ||
        previous.expires > expires)
    )
      return [409, {}];
    if (!previous && this.#devices.size >= 64) return [429, {}];
    const next = new Map();
    for (const grant of grants) {
      if (
        !Array.isArray(grant) ||
        grant.length !== 3 ||
        grant.some((v) => typeof v !== "string" || v.includes("\n"))
      )
        return [400, {}];
      const [tag, rights, proof] = grant;
      const record = [
        participant
          ? "mesh-talk-directory-participant-v2"
          : "mesh-talk-availability-grant-v1",
        owner,
        writer,
        generation,
        end,
        tag,
        rights,
      ].join("\n");
      const same = previous?.grants.get(tag);
      if (
        next.has(tag) ||
        (!(
          previous?.through === through &&
          previous.participant === participant &&
          previous.generation === BigInt(generation) &&
          same?.[1] === rights &&
          same[2] === proof
        ) &&
          !(participant ? this.#checks.participant : this.#checks.grant)(
            now,
            record,
            proof,
          ))
      )
        return [403, {}];
      next.set(tag, grant);
    }
    const current = {
      owner,
      participant,
      lease,
      signature,
      session,
      through,
      expires,
      generation: BigInt(generation),
      sequence: BigInt(sequence),
      grants: next,
      stream: stream?.id,
    };
    this.#devices.set(device, current);
    // Resolve only authorized references against provisioned accounts. No
    // per-contact timers, arbitrary Durable Object names or mailbox reads.
    if (
      this.#routing?.through !== through ||
      this.#routing.owner !== owner ||
      this.#routing.participant !== participant
    ) {
      const routes = new Map();
      for (const peer of (env.ACCOUNT_KEYS ?? "").split(",")) {
        if (peer !== owner && /^[a-f0-9]{64}$/.test(peer))
          routes.set(
            (participant
              ? this.#checks.participantReference
              : this.#checks.reference)(owner, peer, through),
            peer,
          );
      }
      this.#routing = { owner, through, routes, participant };
    }
    const routes = this.#routing.routes;
    const proofs = [];
    const active = () =>
      this.#devices.get(device) === current && expires > seconds() && allowed();
    const result = { proofs };
    const preferPublic = participant && data.preferAnnouncements === true;
    const directory = async () => {
      try {
        const page = await federated({ lease, signature, grants });
        result.coverage = page?.coverage ?? "unavailable";
        if (stream && page?.changes) result.changes = page.changes;
        else if (page?.peers) result.peers = page.peers;
        if (preferPublic) return publicAccounts(page);
      } catch {
        result.coverage = "unavailable";
      }
    };
    // Older viewers may depend on receiving reciprocal proofs even when
    // there is an announcement. Keep their parallel, independent requests.
    const lookups = [];
    let covered;
    if (participant && grants.length && federated && active()) {
      if (preferPublic) covered = await directory();
      else lookups.push(directory());
    }
    const pending = [];
    for (const [tag, rights] of grants) {
      const peer = routes.get(tag);
      if (peer && rights.includes("s") && !covered?.has(peer)) pending.push(peer);
    }
    // Limit concurrent calls separately from the total authorized interest set.
    const run = async () => {
      while (pending.length && active()) {
        const peer = pending.pop();
        try {
          const proof = await env.MAIL.getByName(peer).readAvailability(
            peer,
            owner,
          );
          if (proof) proofs.push(proof);
        } catch {
          // Missing coverage never establishes an offline observation.
        }
      }
    };
    const workers = Math.min(pending.length, 4);
    for (let i = 0; i < workers; i++) lookups.push(run());
    await Promise.all(lookups);
    return active() ? [200, result] : [403, {}];
  }
}

// A deployment may pin a directory carrier and up to four of its bridges.
// They see only voluntary, signed participant records. No mailbox, chat
// target, local nickname, sealed replica or inventory crosses this boundary.
export function directoryPins(env) {
  const [source, ...devices] = (env.DIRECTORY_BRIDGES ?? "").split(",");
  if (
    !devices.length ||
    devices.length > 4 ||
    ![source, ...devices].every((key) => /^[a-f0-9]{64}$/.test(key)) ||
    !(env.ACCOUNT_KEYS ?? "").split(",").includes(source)
  )
    return;
  return { source, devices };
}

// One short-lived ticket per viewer device. Results are collected on the
// next existing foreground turn; an unreachable relay never blocks a lease.
export class DirectoryInterests {
  #pending = new Map();
  #checks;
  constructor(checks) {
    this.#checks = checks;
  }
  clear() {
    this.#pending.clear();
  }
  #prune(now) {
    for (const [key, job] of this.#pending)
      if (job.end <= now) this.#pending.delete(key);
  }
  request({ lease, signature, grants }, bridges, send) {
    const now = Math.floor(Date.now() / 1000);
    this.#prune(now);
    const [, owner, device, , through, , , expiry] = lease.split("\n");
    const key = owner + "/" + device;
    const last = this.#pending.get(key);
    if (
      Number(expiry) <= now ||
      !grants.length ||
      (!last && this.#pending.size >= 64)
    )
      return;
    const audience = new Set(grants.map(([tag]) => tag));
    const peers = [];
    let bytes = 0;
    if (last && last.through === through) {
      for (const [tag, { peer, source, size }] of last.found) {
        if (
          bridges.has(source) &&
          audience.has(tag) &&
          peer.expires_at_secs > now &&
          bytes + size <= 64 * 1024
        ) {
          bytes += size;
          peers.push(peer);
        }
      }
    }
    const answered =
      last?.through === through &&
      [...last.responders].some((source) => bridges.has(source));
    const page = answered ? { coverage: "answered", peers } : undefined;
    if (!bridges.size) return { coverage: "disconnected" };
    if (last && last.started + 3 > now) return page ?? { coverage: "pending" };
    const ticket = Array.from(
      crypto.getRandomValues(new Uint8Array(32)),
      (byte) => byte.toString(16).padStart(2, "0"),
    ).join("");
    const frame =
      "directory/" +
      ticket +
      "/" +
      JSON.stringify({ availability: 2, lease, signature, grants });
    const sent = new Set();
    for (const [source, socket] of bridges) {
      try {
        send(socket, frame);
        sent.add(source);
      } catch {
        /* socket retired */
      }
    }
    if (sent.size)
      this.#pending.set(key, {
        ticket,
        started: now,
        end: Number(expiry),
        owner,
        through,
        audience,
        sent,
        found: new Map(),
        responders: new Set(),
      });
    return page ?? { coverage: sent.size ? "pending" : "disconnected" };
  }
  accept(source, ticket, peers) {
    const now = Math.floor(Date.now() / 1000);
    this.#prune(now);
    const job = [...this.#pending.values()].find(
      (job) => job.ticket === ticket,
    );
    if (
      !job ||
      !job.sent.has(source) ||
      !Array.isArray(peers) ||
      peers.length > job.audience.size
    )
      return false;
    const matches = new Map();
    for (const peer of peers) {
      const key = peer?.announce?.account_cert?.account_ed25519_pub;
      if (
        !Array.isArray(key) ||
        key.length !== 32 ||
        key.some((n) => !Number.isInteger(n) || n < 0 || n > 255) ||
        peer.announce.post_office !== false ||
        !Number.isSafeInteger(peer.expires_at_secs) ||
        peer.expires_at_secs > now + 15
      )
        return false;
      if (peer.expires_at_secs <= now) continue;
      const account = key.map((n) => n.toString(16).padStart(2, "0")).join("");
      const tag = this.#checks.participantReference(
        job.owner,
        account,
        BigInt(job.through),
      );
      if (!job.audience.has(tag) || matches.has(tag)) return false;
      matches.set(tag, {
        peer,
        source,
        size: new TextEncoder().encode(JSON.stringify(peer)).length,
      });
    }
    job.sent.delete(source);
    job.responders.add(source);
    for (const [tag, match] of matches)
      if (
        (job.found.get(tag)?.peer.expires_at_secs ?? 0) <
        match.peer.expires_at_secs
      )
        job.found.set(tag, match);
    return true;
  }
}

// Volatile federation state belongs to the pinned inventory object, independent
// of viewer sessions. Keep provenance so removing one relay cannot suppress
// another relay's copy of the same device.
const localOffice = Symbol("locally registered devices");
export class PublicAnnouncements {
  #sources = new Map();
  #subscriptions = new Map();
  #changed = new Set();
  #checks;
  constructor(checks) {
    this.#checks = checks;
  }
  clear() {
    this.#sources.clear();
    this.#subscriptions.clear();
    this.#changed.clear();
  }
  revoke(source) {
    this.#sources.delete(source);
  }
  #prune(now) {
    for (const [key, sub] of this.#subscriptions)
      if (sub.end <= now) this.#subscriptions.delete(key);
    for (const [source, rows] of this.#sources) {
      for (const [id, row] of rows)
        if (row.peer.expires_at_secs <= now) rows.delete(id);
      if (!rows.size) this.#sources.delete(source);
    }
  }
  #live(pins, except) {
    const merged = new Map();
    for (const [source, rows] of this.#sources) {
      if ((source !== localOffice && !pins.has(source)) || source === except) continue;
      for (const [id, row] of rows) {
        if ((merged.get(id)?.peer.expires_at_secs ?? 0) < row.peer.expires_at_secs)
          merged.set(id, row);
      }
    }
    return merged;
  }
  // A local registration uses the same verification, deadline and device
  // merge as an import. Its mailbox and signed watch stay on the account.
  register(account, device, peer) {
    const now = Number(seconds());
    this.#prune(now);
    const rows = this.#sources.get(localOffice) ?? new Map();
    const row = announcement(this.#checks, peer, now);
    if (!row || row.account !== account || row.peer.expires_at_secs <= now ||
        row.device !== device) return false;
    const id = row.peer.announce.user_id;
    const old = rows.get(id);
    if (old && old.peer.expires_at_secs >= row.peer.expires_at_secs) return false;
    if (!old && (rows.size >= 1024 ||
        [...rows.values()].filter(item => item.account === account).length >= 64)) return false;
    this.#mark(old,row);
    rows.set(id, row);
    this.#sources.set(localOffice, rows);
    return true;
  }
  withdraw(account, device) {
    for (const [key, sub] of this.#subscriptions)
      if (sub.owner === account && (!device || sub.device === device)) this.#subscriptions.delete(key);
    const rows = this.#sources.get(localOffice);
    if (!rows) return;
    for (const [id, row] of rows) {
      if (row.account === account && (!device || row.device === device)) rows.delete(id);
    }
  }
  exchange(source, pins, { peers, after }) {
    if (!pins.has(source) || !Array.isArray(peers) || peers.length > 32 ||
        typeof after !== "string" || !/^(?:[a-f0-9]{32})?$/.test(after))
      return;
    const now = Number(seconds());
    this.#prune(now);
    const rows = this.#sources.get(source) ?? new Map();
    const updates = new Map();
    let added = 0;
    for (const peer of peers) {
      const row = announcement(this.#checks, peer, now);
      if (!row) return;
      const id = row.peer.announce.user_id;
      if (row.peer.expires_at_secs <= now) continue;
      if (updates.has(id)) return;
      const old = rows.get(id);
      if (old && old.peer.expires_at_secs >= row.peer.expires_at_secs) continue;
      if (!old) added++;
      updates.set(id, row);
    }
    if (rows.size + added > 1024) return;
    const others = this.#live(pins, source);
    let changed = false;
    for (const [id, row] of updates) {
      if ((others.get(id)?.peer.expires_at_secs ?? 0) < row.peer.expires_at_secs)
        changed = true;
      this.#mark(rows.get(id) ?? others.get(id),row);
      rows.set(id, row);
    }
    if (rows.size) this.#sources.set(source, rows);
    const value = { peers: [] };
    let size = 0;
    for (const id of [...others.keys()].sort()) {
      if (id <= after) continue;
      const row = others.get(id);
      if ((rows.get(id)?.peer.expires_at_secs ?? 0) >= row.peer.expires_at_secs) continue;
      if (value.peers.length === 32 || size + row.size > 60 * 1024) {
        value.next = value.peers.at(-1).announce.user_id;
        break;
      }
      value.peers.push(row.peer);
      size += row.size;
    }
    return { changed, value };
  }
  // Only a new identity or changed signed announcement needs immediate
  // fan-out. Deadline-only renewals ride the next existing lease response.
  #mark(old,row) {
    if (this.#subscriptions.size && (!old ||
        old.peer.announce.sig.join() !== row.peer.announce.sig.join()))
      this.#changed.add(row.account);
  }
  #delta(sub,peers,reset,renew) {
    const changed = [], fresh = [];
    const known = new Map();
    for (const peer of peers) {
      const id = peer.announce.user_id;
      const signature = peer.announce.sig.join();
      const old = sub.known.get(id);
      if (reset || old?.signature !== signature) changed.push(peer);
      else if (renew && old.until !== peer.expires_at_secs) fresh.push([id,peer.expires_at_secs]);
      else {
        known.set(id,old);
        continue;
      }
      known.set(id,{signature,until:peer.expires_at_secs});
    }
    if (!renew && !changed.length) return;
    sub.known = known;
    return {id:sub.id,version:++sub.version,reset,peers:changed,fresh};
  }
  subscribe({lease,grants},stream,peers) {
    const [,owner,device,,through,,,expiry] = lease.split("\n");
    const key = owner + "/" + device;
    const prior = this.#subscriptions.get(key);
    const end = Math.min(Number(expiry),stream.expires);
    if (end <= Number(seconds()) || (!prior && this.#subscriptions.size >= 64)) return;
    const audience = grants.filter(([,rights]) => rights.includes("s")).map(([tag]) => tag);
    const reset = !prior || prior.id !== stream.id || prior.version !== stream.version ||
      prior.through !== through || prior.tags.join() !== audience.join();
    // The credential and mailbox never enter the retained subscription.
    const sub = {owner,device,through,end,tags:audience,id:stream.id,
      version:reset ? 0 : prior.version,known:reset ? new Map() : prior.known};
    this.#subscriptions.set(key,sub);
    return this.#delta(sub,peers,reset,true);
  }
  changes(pins) {
    if (!this.#changed.size) return [];
    this.#prune(Number(seconds()));
    const updates = [];
    for (const sub of this.#subscriptions.values()) {
      if (![...this.#changed].some(account => sub.tags.includes(
        this.#checks.participantReference(sub.owner,account,BigInt(sub.through))))) continue;
      const peers = this.#matching(sub.owner,sub.through,new Set(sub.tags),pins);
      const page = this.#delta(sub,peers,false,false);
      if (page) updates.push({owner:sub.owner,device:sub.device,end:sub.end,page});
    }
    this.#changed.clear();
    return updates;
  }
  read({ lease, grants }, pins) {
    this.#prune(Number(seconds()));
    const [, owner, , , through] = lease.split("\n");
    const audience = new Set(grants.filter(([, rights]) => rights.includes("s")).map(([tag]) => tag));
    return this.#matching(owner,through,audience,pins);
  }
  #matching(owner,through,audience,pins) {
    const best = new Map();
    for (const row of this.#live(pins).values()) {
      const tag = this.#checks.participantReference(owner, row.account, BigInt(through));
      if (audience.has(tag) &&
          (best.get(tag)?.peer.expires_at_secs ?? 0) < row.peer.expires_at_secs)
        best.set(tag, row);
    }
    const peers = [];
    let size = 0;
    for (const {peer, size: bytes} of best.values()) {
      if (size + bytes > 64 * 1024) continue;
      size += bytes;
      peers.push(peer);
    }
    return peers;
  }
}

// Validate in the same Rust announcement verifier as a native relay. Rebuild
// the wire projection so unrelated fields cannot be relayed or retained.
function announcement(checks, peer, now) {
  const a = peer?.announce;
  const c = a?.account_cert;
  const expiry = peer?.expires_at_secs;
  const fixed = (v, n) => Array.isArray(v) && v.length === n &&
    v.every(byte => Number.isInteger(byte) && byte >= 0 && byte < 256);
  if (!Number.isSafeInteger(expiry) || expiry < 0 || expiry > now + 15 ||
      !c || a.post_office !== false || typeof a.user_id !== "string" ||
      !/^[a-f0-9]{32}$/.test(a.user_id) || typeof a.name !== "string" ||
      a.name.length > 1024 || !Number.isInteger(a.tcp_port) || a.tcp_port < 1 ||
      a.tcp_port > 65535 || !fixed(a.ed25519_pub, 32) || !fixed(a.x25519_pub, 32) ||
      !fixed(c.account_ed25519_pub, 32) || !fixed(c.device_ed25519_pub, 32) ||
      !c.device_ed25519_pub.every((n, i) => n === a.ed25519_pub[i]) ||
      !fixed(c.signature, 64) || !fixed(a.sig, 64) ||
      !checks.announcement(a.user_id, a.name, a.tcp_port, Uint8Array.from([
        ...a.ed25519_pub, ...a.x25519_pub, ...c.account_ed25519_pub, ...c.signature, ...a.sig,
      ]))) return;
  const {user_id, name, tcp_port, ed25519_pub, x25519_pub, sig} = a;
  const {account_ed25519_pub, device_ed25519_pub, signature} = c;
  const clean = { expires_at_secs: expiry, announce: {
    user_id, name, tcp_port, ed25519_pub, x25519_pub, sig, post_office: false,
    account_cert: {account_ed25519_pub, device_ed25519_pub, signature},
  }};
  return {
    peer: clean,
    account: account_ed25519_pub.map(n => n.toString(16).padStart(2, "0")).join(""),
    device: ed25519_pub.map(n => n.toString(16).padStart(2, "0")).join(""),
    size: new TextEncoder().encode(JSON.stringify(clean)).length + 1,
  };
}
