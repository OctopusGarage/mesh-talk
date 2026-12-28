// Control only. Each packet travels through the authenticated group call signal path.
export const DISTRIBUTED_CAPACITY = 8;
export type TrackControl =
  | {
      op: "want";
      opus?: true;
      receiverKey: string;
      hosts: string[];
      retry?: true;
      degraded?: true;
      generation?: number;
    }
  | {
      op: "allocate";
      stream: string;
      host: string;
      devices: string[];
      upstream?: string;
    }
  | {
      op: "allocated";
      stream: string;
      publisher: string;
      subscribers: Record<string, string>;
    }
  | { op: "unavailable" | "release"; stream: string }
  | {
      op: "receive";
      codec?: "opus";
      stream: string;
      generation: number;
      ticket: string;
      senderKey: string;
      wrappedKey: string;
      publicKey: string;
    };
const point = (value: unknown): value is string =>
  typeof value === "string" && /^04[0-9a-f]{128}$/.test(value);
const device = (x: unknown): x is string =>
  typeof x === "string" && /^[0-9a-f]{32}$/.test(x);
const list = (x: unknown): x is string[] =>
  Array.isArray(x) &&
  x.length <= DISTRIBUTED_CAPACITY &&
  x.every(device) &&
  new Set(x).size === x.length;
const ticket = (x: unknown): x is string =>
  typeof x === "string" && x.length > 0 && x.length <= 2048;
export function parseTrackControl(x: unknown): TrackControl | null {
  if (!x || typeof x !== "object") return null;
  const v = x as Record<string, unknown>;
  if (v.op === "want")
    return list(v.hosts) && point(v.receiverKey)
      ? {
          op: "want",
          ...(v.opus === true ? { opus: true } : {}),
          hosts: v.hosts,
          receiverKey: v.receiverKey,
          ...(v.retry === true ? { retry: true } : {}),
          ...(v.retry === true && v.degraded === true
            ? { degraded: true }
            : {}),
          ...(v.retry === true &&
          Number.isSafeInteger(v.generation) &&
          Number(v.generation) > 0
            ? { generation: Number(v.generation) }
            : {}),
        }
      : null;
  const stream = v.stream;
  if (
    typeof stream !== "string" ||
    !/^[0-9a-f]{32}\.[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(
      stream,
    )
  )
    return null;
  switch (v.op) {
    case "release":
    case "unavailable":
      return { op: v.op, stream };
    case "allocate":
      return device(v.host) &&
        list(v.devices) &&
        v.devices.length > 0 &&
        (v.upstream === undefined || ticket(v.upstream))
        ? {
            op: v.op,
            stream,
            host: v.host,
            devices: v.devices,
            ...(v.upstream ? { upstream: v.upstream } : {}),
          }
        : null;
    case "allocated": {
      if (
        !ticket(v.publisher) ||
        !v.subscribers ||
        typeof v.subscribers !== "object" ||
        Array.isArray(v.subscribers)
      )
        return null;
      const entries = Object.entries(v.subscribers);
      return entries.length <= DISTRIBUTED_CAPACITY &&
        entries.every(([d, t]) => device(d) && ticket(t))
        ? {
            op: v.op,
            stream,
            publisher: v.publisher,
            subscribers: Object.fromEntries(entries),
          }
        : null;
    }
    case "receive":
      return (v.codec === undefined || v.codec === "opus") &&
        Number.isSafeInteger(v.generation) &&
        Number(v.generation) > 0 &&
        ticket(v.ticket) &&
        !("secret" in v) &&
        typeof v.wrappedKey === "string" &&
        /^[0-9a-f]{80}$/.test(v.wrappedKey) &&
        point(v.senderKey) &&
        point(v.publicKey)
        ? {
            op: v.op,
            stream,
            generation: Number(v.generation),
            ...(v.codec === "opus" ? { codec: "opus" } : {}),
            ticket: v.ticket,
            senderKey: v.senderKey,
            wrappedKey: v.wrappedKey,
            publicKey: v.publicKey,
          }
        : null;
    default:
      return null;
  }
}
