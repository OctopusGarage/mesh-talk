// Volatile, per active writer. A quiet or hibernated instance never wakes
// for a sample. Keep only fixed counters, even for unrecognized input.
export class OfficeUsage {
  #since;
  #sample;

  constructor(now = Date.now()) {
    this.#reset(now);
  }

  #reset(now) {
    this.#since = now;
    this.#sample = {
      challenges: 0,
      reads: 0,
      deposits: 0,
      accepted: 0,
      reused: 0,
      denied: 0,
      full: 0,
      rowLimit: 0,
      byteLimit: 0,
      evicted: 0,
      retired: 0,
      presence: 0,
      other: 0,
      socket: 0,
      limited: 0,
      unavailable: 0,
    };
  }

  mailEvicted(count) {
    this.#sample.evicted += count;
  }

  mailFull(rows) {
    if (rows) this.#sample.rowLimit++;
    else this.#sample.byteLimit++;
  }

  record(action, socket, status, now = Date.now()) {
    const sample = this.#sample;
    switch (action) {
      case "challenge":
        sample.challenges++;
        break;
      case "read":
        sample.reads++;
        break;
      case "deposit":
        sample.deposits++;
        if (status === 201) sample.accepted++;
        if (status === 200) sample.reused++;
        if (status === 403) sample.denied++;
        if (status === 507) sample.full++;
        if (status === 410) sample.retired++;
        break;
      case "presence":
      case "presence-bridge":
      case "directory":
        sample.presence++;
        break;
      default:
        sample.other++;
    }
    if (socket === "inventory" || socket === "mail") sample.socket++;
    if (status === 429) sample.limited++;
    if (status === 503) sample.unavailable++;
    const elapsed = now - this.#since;
    if (elapsed < 300_000) return;
    this.#reset(now);
    return {
      operation: "office_usage",
      seconds: Math.floor(elapsed / 1000),
      ...sample,
    };
  }
}
