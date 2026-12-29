import type { PeerInfo } from "./types";

// Snapshot only. Native service admission rechecks identity, route and grants.
// A service-qualified list may include routed peers. Direct browsing also
// supports older hosts that omit the reachability flags.
type Selection =
  | { kind: "direct"; self: string | null | undefined; offices: boolean }
  | { kind: "service"; devices: ReadonlySet<string> };

export function* resourcePeers(
  roster: readonly PeerInfo[],
  selection: Selection,
) {
  for (const peer of roster) {
    if (peer.online === false) continue;
    if (selection.kind === "direct") {
      if (
        peer.user_id === selection.self ||
        peer.directly_reachable === false ||
        (peer.post_office && !selection.offices)
      )
        continue;
    } else if (peer.post_office || !selection.devices.has(peer.user_id))
      continue;
    yield peer;
  }
}

interface ResourceCopy {
  origin: { source: string; device: string };
  file: { id: string; sha256?: string; size: number };
}

// Group metadata within a single authorized listing. Preserve each source
// and its original version for independent authorization on retrieval.
export function indexResourceCopies<T extends ResourceCopy>(
  rows: readonly T[],
) {
  // Keep only the ordinal of each validated key after indexing. Filtering
  // still visits rows in discovery order, including non-adjacent copies.
  const ordinals = new Map<string, number>();
  const ids = rows.map(({ origin, file }) => {
    const key =
      file.sha256 && /^[a-f0-9]{64}$/i.test(file.sha256)
        ? JSON.stringify([file.sha256.toLowerCase(), file.size])
        : JSON.stringify([origin.source, origin.device, file.id]);
    const prior = ordinals.get(key);
    if (prior !== undefined) return prior;
    const id = ordinals.size;
    ordinals.set(key, id);
    return id;
  });
  return {
    count: ordinals.size,
    select(include: (row: T) => boolean = () => true) {
      const groups = new Map<number, T[]>();
      rows.forEach((row, i) => {
        if (!include(row)) return;
        const id = ids[i];
        const found = groups.get(id);
        if (found) found.push(row);
        else groups.set(id, [row]);
      });
      return [...groups.values()];
    },
  };
}

// A prioritized page may complete out of order. Track queued and failed
// offsets together so an earlier retry cannot enqueue a second continuation.
export function pageFrontier(
  pages: Iterable<{ device: string; offset: number }>,
  pageSize: number,
) {
  const furthest = new Map<string, number>();
  for (const page of pages)
    furthest.set(
      page.device,
      Math.max(furthest.get(page.device) ?? 0, page.offset),
    );
  return {
    retire(device: string) {
      furthest.delete(device);
    },
    advance(device: string, offset: number, step = pageSize) {
      if (offset < (furthest.get(device) ?? 0)) return;
      const next = offset + step;
      furthest.set(device, next);
      return next;
    },
  };
}
