import type { PresenceDevice } from "@/lib/types";
import { invoke } from "@tauri-apps/api/core";

const LIMIT = 1024;
const CHECKPOINT_SECONDS = 60;
const accountId = /^[0-9a-f]{32}$/;
type Rows = [string, number][];
type Operation =
  { kind: "load" } | { kind: "import" | "observe" | "devices"; rows: Rows };

function request(owner: string, account: string, operation: Operation) {
  return invoke<Rows | null>("contact_observations", {
    owner,
    account,
    operation,
  });
}

function legacyRows(key: string, account: string): Rows {
  const encoded = localStorage.getItem(key);
  if (!encoded) return [];
  if (encoded.length > 65536) throw new Error("Contact history exceeds budget");
  const rows: unknown = JSON.parse(encoded);
  if (!Array.isArray(rows) || rows.length > LIMIT)
    throw new Error("Invalid contact history");
  return rows.filter(
    (row): row is [string, number] =>
      Array.isArray(row) &&
      row.length === 2 &&
      typeof row[0] === "string" &&
      row[0] !== account &&
      accountId.test(row[0]) &&
      Number.isSafeInteger(row[1]) &&
      row[1] > 0,
  );
}

// Serialize checkpoint/load across the handoff to a replacement poller.
let pending: Promise<unknown> = Promise.resolve();
function ordered<T>(task: () => Promise<T>) {
  const next = pending.then(task);
  pending = next.catch(() => {});
  return next;
}

export function openContactLastSeen(
  owner: string,
  account: string,
  current = () => true,
) {
  const key = `presence.last-seen.v1:${encodeURIComponent(owner)}:${account}`;
  const entries = new Map<string, number>();
  const changed = new Map<string, number>();
  let loaded = false;
  let deletionRevision = 0;
  let lastWrite = 0;
  let writing = false;
  async function load(): Promise<void> {
    if (loaded || !current()) return;
    const beforeLoad = deletionRevision;
    let rows = await request(owner, account, { kind: "load" });
    if (!current()) return;
    if (rows === null) {
      rows = await request(owner, account, {
        kind: "import",
        rows: legacyRows(key, account),
      });
      if (!rows) throw new Error("Contact history import failed");
      if (!current()) return;
    }
    // A completed native deletion may have overtaken the reply to this read.
    if (beforeLoad !== deletionRevision) return load();
    // New live observations already made during IPC retain their newer age.
    const live = [...entries];
    entries.clear();
    for (const [id, at] of [...rows, ...live]) {
      if (at <= (entries.get(id) ?? 0)) continue;
      entries.delete(id);
      entries.set(id, at);
    }
    while (entries.size > LIMIT) entries.delete(entries.keys().next().value!);
    loaded = true;
    try {
      localStorage.removeItem(key);
    } catch {
      /* Native rows take precedence on restart. */
    }
  }
  return {
    entries,
    load: () => ordered(load),
    observe(id: string, at: number) {
      if (
        !accountId.test(id) ||
        id === account ||
        !Number.isSafeInteger(at) ||
        at <= (entries.get(id) ?? 0)
      )
        return false;
      const first = !entries.has(id) && entries.size < LIMIT;
      entries.delete(id);
      entries.set(id, at);
      if (entries.size > LIMIT) {
        const evicted = entries.keys().next().value!;
        entries.delete(evicted);
        changed.delete(evicted);
      }
      changed.set(id, at);
      return first;
    },
    checkpoint(now: number, immediate: boolean) {
      if (
        !changed.size ||
        writing ||
        (!immediate && now - lastWrite < CHECKPOINT_SECONDS)
      )
        return;
      writing = true;
      lastWrite = now;
      return ordered(async () => {
        await load();
        if (!loaded || !current()) return;
        const rows = [...changed];
        if (!rows.length) return;
        await request(owner, account, { kind: "observe", rows });
        for (const [id, at] of rows)
          if (changed.get(id) === at) changed.delete(id);
      }).finally(() => {
        writing = false;
      });
    },
    forget(id: string) {
      deletionRevision++;
      entries.delete(id);
      changed.delete(id);
    },
  };
}

// A separate native history keeps sibling device IDs out of contact history.
// Only the certified roster can seed a missing timestamp, once per device.
export const DEVICE_OFFLINE_SECONDS = 3 * 24 * 60 * 60;
export function openDeviceLastSeen(
  owner: string,
  account: string,
  current: () => boolean,
  publish: (entries: ReadonlyMap<string, number>) => void,
) {
  let entries = new Map<string, number>();
  const pendingRows = new Map<string, number>();
  let loaded = false;
  let writing = false;
  let lastAttempt = -Infinity;
  let urgent = false;
  function checkpoint(now: number, refresh = false) {
    if (writing || !current() || (!refresh && loaded && !pendingRows.size))
      return;
    if (
      now >= lastAttempt &&
      now - lastAttempt < CHECKPOINT_SECONDS &&
      !refresh
    )
      return;
    writing = true;
    urgent = false;
    lastAttempt = now;
    const rows = [...pendingRows];
    void ordered(async () => {
      if (!current()) return;
      const saved = await request(owner, account, { kind: "devices", rows });
      if (!current() || !saved) return;
      loaded = true;
      for (const [id, at] of rows)
        if (pendingRows.get(id) === at) pendingRows.delete(id);
      entries = new Map(saved);
      for (const [id, at] of pendingRows)
        if (at > (entries.get(id) ?? 0)) entries.set(id, at);
      publish(entries);
    })
      .catch(() => {
        // Retry on the existing presence refresh. Unknown ages remain visible.
      })
      .finally(() => {
        writing = false;
        // A returning device may have been seen while the initial read was in flight.
        if (urgent && loaded) checkpoint(Math.floor(Date.now() / 1000), true);
      });
  }
  return {
    checkpoint,
    ensureRoster(ids: string[]) {
      if (loaded && ids.some((id) => !entries.has(id)))
        checkpoint(Math.floor(Date.now() / 1000), true);
    },
    observe(devices: readonly PresenceDevice[], now: number, latency: number) {
      let immediate = false;
      for (const { user_id: id, evidence } of devices) {
        if (!accountId.test(id) || id === account) continue;
        for (const e of evidence) {
          if (e.source === "self" || e.expires_in_secs <= latency) continue;
          const at = now - latency - e.last_seen_secs;
          const previous = entries.get(id) ?? 0;
          if (!Number.isSafeInteger(at) || at <= previous) continue;
          if (!entries.has(id) && entries.size >= LIMIT) continue;
          if (now - previous >= DEVICE_OFFLINE_SECONDS) immediate = true;
          entries.set(id, at);
          pendingRows.set(id, at);
        }
      }
      if (immediate) {
        urgent = true;
        publish(entries);
      }
      checkpoint(now, immediate);
    },
  };
}
