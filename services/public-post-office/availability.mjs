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
      const tag = this.#checks.reference(owner, viewer, entry.through);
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
  async exchange(env, { account, device }, data, allowed) {
    const now = seconds();
    this.#prune(now);
    const { lease, signature, grants } = data;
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
      (previous.generation > BigInt(generation) ||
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
        "mesh-talk-availability-grant-v1",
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
          previous.generation === BigInt(generation) &&
          same?.[1] === rights &&
          same[2] === proof
        ) &&
          !this.#checks.grant(now, record, proof))
      )
        return [403, {}];
      next.set(tag, grant);
    }
    const current = {
      owner,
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
    if (this.#routing?.through !== through || this.#routing.owner !== owner) {
      const routes = new Map();
      for (const peer of (env.ACCOUNT_KEYS ?? "").split(",")) {
        if (peer !== owner && /^[a-f0-9]{64}$/.test(peer))
          routes.set(this.#checks.reference(owner, peer, through), peer);
      }
      this.#routing = { owner, through, routes };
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
    await Promise.all(Array.from({ length: Math.min(pending.length, 4) }, run));
    return active() ? [200, { proofs }] : [403, {}];
  }
}
