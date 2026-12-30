import { hex } from "../../packages/web-protocol/envelope.js";

// One instance per account writer. Only the attempt budget survives eviction.
// All map changes are synchronous, including consumption inside transactionSync.
export class AccountChallenges {
  #pending = new Map();
  #issued = new Set();
  #coldUntil;
  #window;
  #reserved = new Map();

  constructor(sql, checks) {
    this.sql = sql;
    this.checks = checks;
    this.#coldUntil = Date.now() + checks.challengeLifetimeMs(0, 0);
    // Retire outstanding SQL proofs from the previous host version. A rollback
    // must never be able to spend a proof a second time.
    sql.exec("DELETE FROM challenge");
  }

  // Charge before use. A live socket can reserve its next few attempts in
  // one write. The durable value is an upper bound even if the writer is
  // evicted between frames. HTTP and all sockets share the same device slot.
  #charge(device, now, socket) {
    const { sql, checks } = this;
    const window = Math.floor(now / checks.challengeWindowMs);
    if (window !== this.#window) {
      this.#reserved.clear();
      this.#window = window;
    }
    const slot = this.#reserved.get(device);
    if (slot?.remaining) {
      slot.remaining--;
      return true;
    }
    const prior = sql.exec("SELECT window,attempts FROM rate WHERE device=?", device)
      .toArray()[0];
    // Reuse a device's row across minute boundaries. Only a new device needs
    // space in the bounded table, so ordinary reads never scan other devices.
    let devices = 0;
    if (!prior) {
      sql.exec("DELETE FROM rate WHERE window<>?", window);
      devices = sql.exec("SELECT COUNT(*) AS n FROM rate").one().n;
    }
    const attempts = checks.challengeAttempt(devices, prior?.window === window ? prior.attempts : 0);
    if (attempts == null) return false;
    let charged = attempts;
    // A durable charge without a live slot can mean repeated evictions.
    // Resume one at a time until this writer consumes a valid bridge proof.
    let block = socket ? 4 : 1;
    if (socket === "inventory") {
      if (slot?.verified) block = 8;
      else if (!slot && prior?.window === window) block = 1;
    }
    for (let extra = 1; extra < block; extra++) {
      const next = checks.challengeAttempt(devices, charged);
      if (next == null) break;
      charged = next;
    }
    sql.exec(
      "INSERT INTO rate(device,window,attempts) VALUES(?,?,?) ON CONFLICT(device) DO UPDATE SET attempts=excluded.attempts,window=excluded.window",
      device, window, charged,
    );
    if (socket) this.#reserved.set(device, {
      remaining: charged - attempts, verified: slot?.verified ?? false,
    });
    return true;
  }

  issue({ device, mailbox }, now, socket = false) {
    if (!this.#charge(device, now, socket)) return;
    // Capacity failures still cost an attempt. No timer or storage sweep.
    let scoped = 0;
    for (const [key, entry] of this.#pending) {
      if (entry.expires <= now) this.#pending.delete(key);
      else if (entry.device === device && entry.mailbox === mailbox) scoped++;
    }
    const lifetime = this.checks.challengeLifetimeMs(this.#pending.size, scoped);
    if (lifetime == null) return;
    const nonce = hex(crypto.getRandomValues(new Uint8Array(32)));
    this.#pending.set(nonce, {
      device, mailbox, expires: now + lifetime,
      inventoryWindow: socket === "inventory" ? this.#window : undefined,
    });
    if (now < this.#coldUntil) this.#issued.add(device);
    else this.#issued.clear();
    return nonce;
  }

  // Only called after signature and current authority checks. A bridge treats
  // 403 as permanent withdrawal, so distinguish an interrupted exchange on
  // cold start. Neither result admits the operation or renews a proof.
  consume({ device, mailbox, nonce }, now) {
    const entry = this.#pending.get(nonce);
    if (!entry && now < this.#coldUntil && !this.#issued.has(device) &&
        this.sql.exec("SELECT 1 FROM rate WHERE device=? AND window>=?", device,
          Math.floor(now / this.checks.challengeWindowMs) - 1).toArray().length)
      return 503;
    if (!entry || entry.device !== device || entry.mailbox !== mailbox || entry.expires <= now)
      return 403;
    this.#pending.delete(nonce);
    const slot = this.#reserved.get(device);
    if (slot && entry.inventoryWindow === this.#window) slot.verified = true;
    return 200;
  }

  invalidate(matches = () => true) {
    for (const [key, entry] of this.#pending)
      if (matches(entry)) this.#pending.delete(key);
    for (const device of this.#reserved.keys())
      if (matches({ device })) this.#reserved.delete(device);
  }
}
