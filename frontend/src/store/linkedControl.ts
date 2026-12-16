import { linkedInput, type LinkedAction } from "@/lib/api/calls";

export const controlLabel = (id: string) => "mesh-linked-input/1/" + id;
export function monitorSize(track: MediaStreamTrack) {
  const { width, height, displaySurface } = track.getSettings();
  if (
    track.readyState !== "live" ||
    displaySurface !== "monitor" ||
    !width ||
    !height
  )
    throw new Error("Single monitor required");
  return { width, height };
}
type Sink = {
  token: string;
  track: MediaStreamTrack;
  owner: string;
  peer: string;
};

// A host-generated challenge bounds the age of in-flight input without
// comparing clocks across computers. Only one native write can be outstanding.
export class LinkedControl {
  private closed = false;
  private timer?: ReturnType<typeof setTimeout>;
  private epoch = "";
  private challenges = new Map<string, number>();
  private last = 0;
  private seq = 0;
  private pending = 0;
  private queue = Promise.resolve();
  private geometry?: ReturnType<typeof monitorSize>;
  constructor(
    private channel: RTCDataChannel,
    private session: string,
    private sink: Sink | undefined,
    private current: () => boolean,
    private ready: () => void,
    private failed: () => void,
  ) {
    channel.onclose = channel.onerror = () => this.fail();
    channel.onmessage = ({ data }) => {
      try {
        this.receive(data);
      } catch {
        this.fail();
      }
    };
    channel.onopen = () => void this.open().catch(() => this.fail());
    if (channel.readyState === "open")
      void this.open().catch(() => this.fail());
  }
  private started = false;
  private async open() {
    if (this.closed || this.started || !this.current()) return;
    this.started = true;
    if (this.sink) {
      const { owner, peer, token, track } = this.sink;
      this.geometry = monitorSize(track);
      await linkedInput.deliver(owner, {
        token,
        peer,
        session: this.session,
        seq: 0,
        at: Date.now(),
        input: { kind: "begin", ...this.geometry },
      });
      if (this.closed || !this.current()) {
        await linkedInput.end(token, this.session);
        return;
      }
    }
    this.last = Date.now();
    this.tick();
  }
  private tick() {
    if (this.closed || !this.current()) return;
    const now = Date.now();
    if (now - this.last >= 3500 || now < this.last) return this.fail();
    if (this.sink) {
      for (const [id, time] of this.challenges)
        if (now - time >= 2000) this.challenges.delete(id);
      const epoch = crypto.randomUUID();
      this.challenges.set(epoch, now);
      this.write({ epoch });
    }
    if (!this.closed) this.timer = setTimeout(() => this.tick(), 1000);
  }
  private write(message: unknown) {
    if (this.closed || !this.current()) return;
    if (
      this.channel.readyState !== "open" ||
      this.channel.bufferedAmount > 8192
    )
      return this.fail();
    try {
      this.channel.send(JSON.stringify(message));
    } catch {
      this.fail();
    }
  }
  send(input: LinkedAction) {
    if (!this.sink && this.epoch)
      this.write({ epoch: this.epoch, seq: ++this.seq, input });
  }
  private receive(data: unknown) {
    if (this.closed || !this.current()) return;
    if (typeof data !== "string" || data.length > 512) return this.fail();
    const { epoch, seq, input } = JSON.parse(data);
    if (typeof epoch !== "string" || epoch.length !== 36) return this.fail();
    const now = Date.now();
    if (!this.sink) {
      const first = !this.epoch;
      this.epoch = epoch;
      this.last = now;
      this.write({ epoch, seq: ++this.seq, input: { kind: "pulse" } });
      if (first && !this.closed) this.ready();
      return;
    }
    const issued = this.challenges.get(epoch);
    if (
      issued === undefined ||
      now - issued >= 2000 ||
      now < issued ||
      seq !== this.seq + 1 ||
      !["point", "key", "pulse"].includes(input?.kind) ||
      this.pending >= 16
    )
      return this.fail();
    this.seq = seq;
    this.last = now;
    this.pending++;
    const { owner, peer, token, track } = this.sink;
    this.queue = this.queue
      .then(async () => {
        if (this.closed || !this.current()) return;
        const size = monitorSize(track);
        if (
          size.width !== this.geometry?.width ||
          size.height !== this.geometry.height ||
          Date.now() - issued >= 2000
        )
          return this.fail();
        await linkedInput.deliver(owner, {
          token,
          peer,
          session: this.session,
          seq,
          at: now,
          input,
        });
        if (!this.closed && seq === 1) this.ready();
      })
      .catch(() => this.fail())
      .finally(() => {
        this.pending--;
      });
  }
  private fail() {
    if (this.closed) return;
    this.close();
    this.failed();
  }
  close() {
    if (this.closed) return;
    this.closed = true;
    clearTimeout(this.timer);
    this.channel.onmessage =
      this.channel.onclose =
      this.channel.onerror =
      this.channel.onopen =
        null;
    this.channel.close();
    if (this.sink) void linkedInput.end(this.sink.token, this.session);
  }
}
