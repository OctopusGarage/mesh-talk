// Device-local presentation history. Keys include both the login and mesh account.
const LIMIT = 1024;
const CHECKPOINT_SECONDS = 60;
const accountId = /^[0-9a-f]{32}$/;

function storageKey(owner: string, account: string) {
  return `presence.last-seen.v1:${encodeURIComponent(owner)}:${account}`;
}

function read(key: string): Map<string, number> {
  try {
    const encoded = localStorage.getItem(key);
    if (!encoded || encoded.length > 65536) return new Map();
    const entries: unknown = JSON.parse(encoded);
    if (!Array.isArray(entries) || entries.length > LIMIT) return new Map();
    return new Map(
      entries.filter(
        (pair) =>
          Array.isArray(pair) &&
          pair.length === 2 &&
          typeof pair[0] === "string" &&
          accountId.test(pair[0]) &&
          Number.isSafeInteger(pair[1]) &&
          pair[1] > 0,
      ),
    );
  } catch {
    return new Map();
  }
}

function write(key: string, entries: Map<string, number>) {
  try {
    if (entries.size) localStorage.setItem(key, JSON.stringify([...entries]));
    else localStorage.removeItem(key);
    return true;
  } catch {
    return false;
  }
}

export function openContactLastSeen(owner: string, account: string) {
  const key = storageKey(owner, account);
  const entries = read(key);
  let dirty = false;
  let lastWrite = 0;
  const flush = (now: number) => {
    if (dirty && write(key, entries)) {
      dirty = false;
      lastWrite = now;
    }
  };
  return {
    entries,
    observe(id: string, at: number) {
      if (
        !accountId.test(id) ||
        id === account ||
        at <= 0 ||
        at <= (entries.get(id) ?? 0)
      )
        return false;
      const first = !entries.has(id) && entries.size < LIMIT;
      entries.delete(id);
      entries.set(id, at);
      if (entries.size > LIMIT) entries.delete(entries.keys().next().value!);
      dirty = true;
      return first;
    },
    checkpoint(now: number, immediate: boolean) {
      if (immediate || now - lastWrite >= CHECKPOINT_SECONDS) flush(now);
    },
    forget(id: string) {
      if (entries.delete(id)) {
        dirty = true;
        flush(Math.floor(Date.now() / 1000));
      }
    },
  };
}

export function forgetStoredContactLastSeen(
  owner: string,
  account: string,
  id: string,
) {
  openContactLastSeen(owner, account).forget(id);
}
