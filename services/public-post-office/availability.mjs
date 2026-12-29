// One ephemeral publisher set per admitted account. The only cross-account
// operation returns a single live proof specifically authorized for the viewer.
const seconds = () => BigInt(Math.floor(Date.now() / 1000));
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
  async exchange(env, { account, device }, data, allowed, federated) {
    const now = seconds();
    this.#prune(now);
    const { lease, signature, grants } = data;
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
    const previous = this.#devices.get(device);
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
    const pending = grants.filter(([, rights]) => rights.includes("s"));
    // Limit concurrent calls separately from the total authorized interest set.
    const run = async () => {
      while (pending.length && active()) {
        const [tag] = pending.pop();
        const peer = routes.get(tag);
        if (!peer) continue;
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
    const result = { proofs };
    const lookups = Array.from({ length: Math.min(pending.length, 4) }, run);
    if (participant && grants.length && active() && federated) {
      lookups.push(
        federated({ lease, signature, grants })
          .then((page) => {
            // Transport coverage is independent of the number of published
            // peers. Only a live, verified announcement can establish presence.
            result.coverage = page?.coverage ?? "unavailable";
            if (page?.peers) result.peers = page.peers;
          })
          .catch(() => {
            result.coverage = "unavailable";
          }),
      );
    }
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
