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
export function groupResourceCopies<T extends ResourceCopy>(
  rows: readonly T[],
): T[][] {
  const groups = new Map<string, T[]>();
  for (const row of rows) {
    const { file, origin } = row;
    const key =
      file.sha256 && /^[a-f0-9]{64}$/i.test(file.sha256)
        ? JSON.stringify([file.sha256.toLowerCase(), file.size])
        : JSON.stringify([origin.source, origin.device, file.id]);
    const found = groups.get(key);
    if (found) found.push(row);
    else groups.set(key, [row]);
  }
  return [...groups.values()];
}
