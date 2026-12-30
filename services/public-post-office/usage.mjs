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
      presence: 0,
      other: 0,
      socket: 0,
      limited: 0,
      unavailable: 0,
    };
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
