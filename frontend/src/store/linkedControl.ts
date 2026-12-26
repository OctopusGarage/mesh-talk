import { nativeScreens } from "./desktopCapture";
import { create } from "zustand";
import { linkedInput, type LinkedAction } from "@/lib/api/calls";

export const controlLabel = (id: string) => "mesh-linked-input/1/" + id;
export function monitorSize(track: MediaStreamTrack) {
  const native = nativeScreens.get(track);
  if (native && track.readyState === "live") return native;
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

// Wall time covers suspend on platforms that pause the monotonic clock.
// Elapsed time prevents a wall-clock adjustment from extending a lease.
function sample() {
  return { wall: Date.now(), elapsed: performance.now() };
}
type Stamp = ReturnType<typeof sample>;
function age(start: Stamp, now: Stamp) {
  const wall = now.wall - start.wall;
  const elapsed = now.elapsed - start.elapsed;
  return wall >= 0 && elapsed >= 0 ? Math.max(wall, elapsed) : Infinity;
}

// A queued callback may run before its overdue timer after resume.
// Keep the original wall expiry for display and check both clocks at admission.
export function linkedDeadline(durationMs: number) {
  const start = sample();
  return {
    until: start.wall + durationMs,
    remaining: () => Math.max(0, durationMs - age(start, sample())),
  };
}

// Clipboard offers are local to the live input channel. No background reads
// or writes. Keep at most one unaccepted text and expire it on the heartbeat.
type ClipboardOffer = { text: string; received: Stamp; valid: () => boolean };
export const useVisitClipboard = create<{
  send?: (text: string) => boolean;
  offer?: ClipboardOffer;
}>(() => ({}));

function validText(value: unknown): value is string {
  return (
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= 1024 &&
    !value.includes("\0")
  );
}

// A host-generated challenge bounds the age of in-flight input without
// comparing clocks across computers. Only one native write can be outstanding.
export class LinkedControl {
  private closed = false;
  private timer?: ReturnType<typeof setTimeout>;
  private epoch = "";
  private challenges = new Map<string, Stamp>();
  private last?: Stamp;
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
    private failed: (reason?: "connectionLost") => void,
  ) {
    channel.onclose = channel.onerror = () => this.fail("connectionLost");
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
  private clipboard = false;
  private sendText = (text: string) => {
    if (
      this.closed ||
      !this.current() ||
      !this.live(sample()) ||
      !this.clipboard ||
      !validText(text)
    )
      return false;
    this.write({ type: "clipboard", text });
    return !this.closed;
  };
  private activate(supported: boolean) {
    this.clipboard = supported;
    if (supported)
      useVisitClipboard.setState({ send: this.sendText, offer: undefined });
    this.ready();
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
    this.last = sample();
    this.tick();
  }
  private live(now: Stamp) {
    if (this.last && age(this.last, now) < 3500) return true;
    this.fail();
    return false;
  }
  private tick() {
    if (this.closed || !this.current()) return;
    const now = sample();
    if (!this.live(now)) return;
    const { send, offer } = useVisitClipboard.getState();
    if (send === this.sendText && offer && age(offer.received, now) >= 30000)
      useVisitClipboard.setState({ offer: undefined });
    if (this.sink) {
      for (const [id, time] of this.challenges)
        if (age(time, now) >= 2000) this.challenges.delete(id);
      const epoch = crypto.randomUUID();
      this.challenges.set(epoch, now);
      this.write({ epoch, clipboard: true });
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
    if (!this.sink && this.epoch && this.live(sample()))
      this.write({ epoch: this.epoch, seq: ++this.seq, input });
  }
  private receive(data: unknown) {
    if (this.closed || !this.current()) return;
    if (typeof data !== "string" || data.length > 6400) return this.fail();
    const { epoch, seq, input, clipboard, type, text } = JSON.parse(data);
    if (type === "clipboard") {
      const now = sample();
      if (!this.clipboard || !validText(text) || !this.live(now)) return;
      if (
        useVisitClipboard.getState().send !== this.sendText ||
        useVisitClipboard.getState().offer
      )
        return;
      const offer: ClipboardOffer = {
        text,
        received: now,
        valid: () => {
          const stamp = sample();
          return (
            useVisitClipboard.getState().offer === offer &&
            !this.closed &&
            this.current() &&
            this.live(stamp) &&
            age(now, stamp) < 30000
          );
        },
      };
      useVisitClipboard.setState({ offer });
      return;
    }
    if (data.length > 512) return this.fail();
    if (typeof epoch !== "string" || epoch.length !== 36) return this.fail();
    const now = sample();
    // A queued message can run before an overdue heartbeat timer.
    if (!this.live(now)) return;
    if (!this.sink) {
      const first = !this.epoch;
      this.epoch = epoch;
      this.last = now;
      this.write({
        epoch,
        seq: ++this.seq,
        input: { kind: "pulse" },
        clipboard: true,
      });
      if (first && !this.closed) this.activate(clipboard === true);
      return;
    }
    const issued = this.challenges.get(epoch);
    if (
      issued === undefined ||
      age(issued, now) >= 2000 ||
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
        const commit = sample();
        if (
          size.width !== this.geometry?.width ||
          size.height !== this.geometry.height ||
          age(issued, commit) >= 2000 ||
          age(now, commit) > 800
        )
          return this.fail();
        await linkedInput.deliver(owner, {
          token,
          peer,
          session: this.session,
          seq,
          at: now.wall,
          input,
        });
        if (!this.closed && seq === 1 && this.current() && this.live(sample()))
          this.activate(clipboard === true);
      })
      .catch(() => this.fail())
      .finally(() => {
        this.pending--;
      });
  }
  private fail(reason?: "connectionLost") {
    if (this.closed) return;
    this.close();
    this.failed(reason);
  }
  close() {
    if (this.closed) return;
    this.closed = true;
    if (useVisitClipboard.getState().send === this.sendText)
      useVisitClipboard.setState({ send: undefined, offer: undefined });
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
