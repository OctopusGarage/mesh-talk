import { linkedInput } from "@/lib/api/calls";
import { monitorSize } from "./linkedControl";
import { create } from "zustand";
import { chat } from "@/lib/api/chat";
import type { CallSignalEvent } from "@/lib/types";
import {
  subscribeSyncInvalidation,
  isDeviceSyncInvalidation,
} from "@/lib/syncInvalidation";
import {
  LinkedView,
  LINKED_PREFIX,
  chooseDisplay,
  releaseDisplay,
  linkedViewBusy,
} from "./linkedView";

const WINDOW_MS = 8 * 60 * 60_000;
type Status = {
  activeInput: boolean;
  control: boolean;
  peer: string;
  until: number;
  phase: "choosing" | "ready" | "connecting" | "sharing";
};
export const usePreparedView = create<{ status: Status | null }>(() => ({
  status: null,
}));

// The selected capture is the grant. No device permission survives WebView loss.
class Preparation {
  readonly until = Date.now() + WINDOW_MS;
  private abort = new AbortController();
  private token?: string;
  private source?: MediaStreamTrack;
  private session?: LinkedView;
  private seen = new Set<string>();
  private unsubscribe?: () => void;
  private timer?: ReturnType<typeof setTimeout>;
  private checking = false;
  private dirty = false;
  constructor(
    private owner: string,
    private peer: string,
    private control: boolean,
  ) {}
  private publish(phase: Status["phase"], activeInput = false) {
    if (current === this)
      usePreparedView.setState({
        status: {
          activeInput,
          control: this.control,
          peer: this.peer,
          until: this.until,
          phase,
        },
      });
  }
  private async linked() {
    return (await chat.getDeviceSyncStatus(this.owner)).some(
      (d) => d.device_id === this.peer,
    );
  }
  async open() {
    this.publish("choosing");
    this.timer = setTimeout(() => this.end(), WINDOW_MS);
    try {
      const track = await chooseDisplay(
        this.owner,
        () => this.end(),
        this.abort.signal,
      );
      if (current !== this) {
        releaseDisplay(track);
        return false;
      }
      this.source = track;
      track.enabled = false;
      track.onended = () => this.end();
      if (
        !(await this.linked()) ||
        current !== this ||
        Date.now() >= this.until ||
        linkedViewBusy() ||
        track.readyState !== "live"
      ) {
        this.end();
        return false;
      }
      if (this.control) {
        monitorSize(track);
        const token = await linkedInput.authorize(this.owner, this.peer, true);
        if (
          current !== this ||
          track.readyState !== "live" ||
          Date.now() >= this.until ||
          linkedViewBusy()
        ) {
          void linkedInput.end(token);
          this.end();
          return false;
        }
        this.token = token;
      }
      this.unsubscribe = subscribeSyncInvalidation((change) => {
        if (isDeviceSyncInvalidation(change, this.owner)) void this.refresh();
      });
      this.publish("ready");
      return true;
    } catch {
      this.end();
      return false;
    }
  }
  private async refresh() {
    if (this.checking) {
      this.dirty = true;
      return;
    }
    this.checking = true;
    try {
      do {
        this.dirty = false;
        if (!(await this.linked())) {
          this.end();
          return;
        }
      } while (this.dirty && current === this);
    } catch {
      this.end();
    } finally {
      this.checking = false;
    }
  }
  offer({ from, payload }: CallSignalEvent) {
    if (
      from !== this.peer ||
      linkedViewBusy() ||
      !this.unsubscribe ||
      !this.source ||
      !payload.startsWith(LINKED_PREFIX) ||
      payload.length > 65536
    )
      return;
    if (Date.now() >= this.until || this.source.readyState !== "live") {
      this.end();
      return;
    }
    let message;
    try {
      message = JSON.parse(payload.slice(LINKED_PREFIX.length));
    } catch {
      return;
    }
    if (
      message?.type !== "offer" ||
      typeof message.id !== "string" ||
      !/^[a-f0-9-]{36}$/.test(message.id) ||
      typeof message.sdp !== "string" ||
      !message.sdp ||
      this.seen.has(message.id)
    )
      return;
    if (this.seen.size >= 128) {
      this.end();
      return;
    }
    const source = this.source;
    const session = new LinkedView(
      from,
      this.owner,
      true,
      ({ phase, control }) => {
        if (this.session !== session || current !== this) return;
        if (phase === "approve")
          void session.acceptPrepared(source, this.token);
        else if (phase === "connecting" || phase === "sharing")
          this.publish(phase, control);
        else if (phase === "ended" || phase === "failed") {
          this.session = undefined;
          this.publish("ready");
        }
      },
      () =>
        current === this &&
        Date.now() < this.until &&
        source.readyState === "live",
    );
    if (!session.start()) return;
    this.seen.add(message.id);
    this.session = session;
  }
  pauseInput() {
    if (!this.token) return;
    this.control = false;
    void linkedInput.end(this.token);
    this.token = undefined;
    if (this.session) this.session.pauseInput();
    else this.publish("ready");
  }
  end() {
    if (current !== this) return;
    current = undefined;
    this.abort.abort();
    this.unsubscribe?.();
    clearTimeout(this.timer);
    this.session?.close();
    if (this.token) void linkedInput.end(this.token);
    if (this.source) releaseDisplay(this.source);
    usePreparedView.setState({ status: null });
  }
}
let current: Preparation | undefined;
export function prepareView(owner: string, peer: string, control = false) {
  if (!owner || !peer || current || linkedViewBusy())
    return Promise.resolve(false);
  current = new Preparation(owner, peer, control);
  return current.open();
}
export function pausePreparedInput() {
  current?.pauseInput();
}
export function revokePreparedView() {
  current?.end();
}
export function prepareIncomingView(event: CallSignalEvent) {
  current?.offer(event);
}
