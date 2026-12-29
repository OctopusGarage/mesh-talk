// Desktop IPC substitute shared by eight isolated renderer frames. Forward only
// along bound capabilities. Nothing in this fixture decodes or mixes media.
export const devices = Array.from({ length: 8 }, (_, i) =>
  (i + 1).toString(16).repeat(32),
);
export const group = "b".repeat(64);
export const offices = ["d".repeat(32), "e".repeat(32)];
export const site = (d: string) => offices[Number(devices.indexOf(d) >= 4)];
export const frequencies = devices.map((_, i) => 325 + i * 150);
// The renderer treats native signed, hex-encoded grants as opaque. Use a
// comparable payload size so group control admission sees realistic tickets.
function ticket() {
  return Array.from(crypto.getRandomValues(new Uint8Array(600)), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");
}
type Scope = { group: string; meeting: string; stream: string };
type Open = Scope & {
  host: string;
  publisherDevice: string;
  subscribers: string[];
  upstream?: string;
};
type Args = Open & {
  handle: string;
  ticket: string;
  mode: string;
  bytes: number[];
  sequence: number;
  deviceId: string;
  groupId: string;
};
type Binding = { grant: Allocation; device: string; mode: string };
type Allocation = Open & {
  delegate: string;
  publisher: string;
  tickets: Record<string, string>;
};
type Media = Scope & {
  owner: string;
  handle: string;
  bytes: number[];
  sequence: number;
};
type Endpoint = {
  signal(from: string, data: string): void;
  media(payload: Media): void;
};
export class FanoutNetwork {
  endpoints = new Map<string, Endpoint>();
  grants = new Set<Allocation>();
  handles = new Map<string, Binding>();
  offline = new Set<string>();
  observed = new Set<string>();
  unsafeGrants = 0;
  memberRelayOpens = 0;
  peakGenerations = 0;
  measure = false;
  impairedListener?: { publisher: string; receiver: string };
  lossReports = 0;
  uploadsAfterReport = 0;
  impairedSizes = new Set<number>();
  counts = new Map<
    string,
    {
      uploads: number;
      crossings: number;
      deliveries: number;
      sealedBytes: number;
      sizes: number[];
    }
  >();
  stopOffice(office: string) {
    this.offline.add(office);
    for (const g of this.grants) if (g.host === office) this.grants.delete(g);
  }
  signal(from: string, target: string, data: string) {
    const packet = JSON.parse(data);
    if (packet.control?.op) this.observed.add(packet.control.op);
    if (
      packet.control?.op === "receive" &&
      (packet.protocol !== "group-voice-3" ||
        "secret" in packet.control ||
        !/^[0-9a-f]{80}$/.test(packet.control.wrappedKey) ||
        !/^04[0-9a-f]{128}$/.test(packet.control.senderKey))
    )
      this.unsafeGrants++;
    if (
      this.impairedListener?.receiver === from &&
      this.impairedListener.publisher === target &&
      packet.control?.retry
    )
      this.lossReports++;
    this.endpoints.get(target)!.signal(from, data);
  }
  invoke(self: string, command: string, args: Args) {
    switch (command) {
      case "group_voice_member":
        return args.groupId === group && devices.includes(args.deviceId)
          ? args.deviceId.repeat(2)
          : null;
      case "group_voice_fanout_candidates":
        return [site(self), self];
      case "group_voice_fanout_open": {
        if (devices.includes(args.host) && args.publisherDevice !== args.host)
          this.memberRelayOpens++;
        if (
          (args.host !== site(self) && args.host !== self) ||
          this.offline.has(args.host)
        )
          throw Error("Unavailable relay");
        if (
          args.upstream &&
          ![...this.grants].some(
            (g) =>
              g.stream === args.stream && g.tickets[self] === args.upstream,
          )
        )
          throw Error("Unbound upstream");
        const allocation = {
          ...args,
          delegate: self,
          publisher: ticket(),
          tickets: Object.fromEntries(
            args.subscribers.map((d) => [d, ticket()]),
          ),
        };
        this.grants.add(allocation);
        this.peakGenerations = Math.max(
          this.peakGenerations,
          [...this.grants].filter(
            (g) =>
              g.publisherDevice === args.publisherDevice &&
              g.host === args.host &&
              g.delegate === self,
          ).length,
        );
        return {
          publisher: allocation.publisher,
          subscribers: allocation.tickets,
        };
      }
      case "group_voice_fanout_connect": {
        const grant = [...this.grants].find(
          (g) =>
            g.group === args.group &&
            g.meeting === args.meeting &&
            g.stream === args.stream &&
            (args.mode === "publish"
              ? g.publisher === args.ticket && g.publisherDevice === self
              : g.tickets[self] === args.ticket),
        );
        if (!grant) throw Error("Unbound endpoint");
        const handle = crypto.randomUUID();
        this.handles.set(handle, { grant, device: self, mode: args.mode });
        return handle;
      }
      case "group_voice_fanout_send": {
        const bound = this.handles.get(args.handle);
        if (!bound || bound.device !== self || bound.mode !== "publish")
          throw Error("Unknown publication");
        const root = bound.grant;
        if (this.lossReports && this.impairedListener?.publisher === self) {
          this.uploadsAfterReport++;
          this.impairedSizes.add(args.bytes.length);
        }
        if (!this.grants.has(root)) return;
        const counts = this.counts.get(self) ?? {
          uploads: 0,
          sealedBytes: 0,
          sizes: [] as number[],
          crossings: 0,
          deliveries: 0,
        };
        if (this.measure) {
          this.counts.set(self, counts);
          counts.uploads++;
          counts.sealedBytes += args.bytes.length;
          counts.sizes.push(args.bytes.length);
        }
        for (const [handle, b] of this.handles) {
          const g = b.grant;
          if (
            b.mode !== "subscribe" ||
            !this.grants.has(g) ||
            g.stream !== root.stream
          )
            continue;
          if (
            g !== root &&
            (!g.upstream || g.upstream !== root.tickets[g.delegate])
          )
            continue;
          if (
            this.impairedListener?.publisher === self &&
            this.impairedListener.receiver === b.device &&
            args.sequence % 4 === 0
          )
            continue;
          this.endpoints.get(b.device)!.media({
            owner: b.device,
            group: g.group,
            meeting: g.meeting,
            stream: g.stream,
            handle,
            sequence: args.sequence,
            bytes: args.bytes,
          });
          if (this.measure) {
            counts.deliveries++;
            if (site(b.device) !== g.host) counts.crossings++;
          }
        }
        if (this.measure) {
          if (site(self) !== root.host) counts.crossings++;
          for (const g of this.grants)
            if (
              g.upstream &&
              g.upstream === root.tickets[g.delegate] &&
              g.host !== root.host
            )
              counts.crossings++;
        }
        return;
      }
      case "group_voice_fanout_disconnect":
        if (this.handles.get(args.handle)?.device === self)
          this.handles.delete(args.handle);
        return;
      case "group_voice_fanout_close":
        for (const g of this.grants)
          if (
            g.delegate === self &&
            g.group === args.group &&
            g.meeting === args.meeting &&
            (!args.stream || g.stream === args.stream)
          )
            this.grants.delete(g);
        return;
      default:
        throw Error("Unknown meeting IPC " + command);
    }
  }
}

declare global {
  interface Window {
    fanoutFixture: FanoutNetwork;
    playedTones: () => number[];
    captureEnded: () => boolean;
  }
}
