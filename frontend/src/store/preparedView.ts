import {
  linkedInput,
  type LinkedLimits,
  defaultLimits,
  grantHours,
  sessionMinutes,
} from "@/lib/api/calls";
import { linkedDeadline } from "./linkedControl";
import { create } from "zustand";
import type { CallSignalEvent } from "@/lib/types";
import {
  subscribeSyncInvalidation,
  isDeviceSyncInvalidation,
} from "@/lib/syncInvalidation";
import {
  type HostApprovalFailure,
  type ViewState,
  LinkedView,
  LINKED_PREFIX,
  chooseDisplay,
  confirmPreparedStop,
  authorizeDisplay,
  releaseDisplay,
  linkedViewBusy,
  liveDisplay,
  isLinkedDevice,
} from "./linkedView";

export type PreparationFailure = HostApprovalFailure | "devicesFailed";
type PreparationEnd = "cancelled" | PreparationFailure;
type PreparationResult = "ready" | PreparationEnd;
type Status = {
  route?: ViewState["route"];
  activeInput: boolean;
  control: boolean;
  peer: string;
  peerName?: string;
  disconnect?: () => void;
  until: number;
  phase: "choosing" | "ready" | "connecting" | "sharing";
};
export const usePreparedView = create<{ status: Status | null }>(() => ({
  status: null,
}));

// The selected capture is the grant. No device permission survives WebView loss.
class Preparation {
  private readonly deadline: ReturnType<typeof linkedDeadline>;
  private abort = new AbortController();
  private token?: string;
  private source?: MediaStreamTrack;
  private session?: LinkedView;
  private seen = new Map<string, symbol>();
  private unsubscribe?: () => void;
  private timer?: ReturnType<typeof setTimeout>;
  private ready = false;
  private ended?: PreparationEnd;
  private checking?: Promise<boolean>;
  private dirty = false;
  constructor(
    private owner: string,
    private peer: string,
    private control: boolean,
    private readonly peerName: string | undefined,
    private readonly limits: LinkedLimits,
  ) {
    this.deadline = linkedDeadline(
      limits.windowHours === 0 ? Infinity : limits.windowHours * 3600000,
    );
  }
  private publish(
    phase: Status["phase"],
    activeInput = false,
    route?: ViewState["route"],
  ) {
    // A click queued for a previous visit must not close the next one.
    // LinkedView.close checks the exact active instance before teardown.
    const visit = this.session;
    if (current === this)
      usePreparedView.setState({
        status: {
          activeInput,
          route,
          control: this.control,
          peer: this.peer,
          peerName: this.peerName,
          disconnect: visit && (() => visit.close()),
          until: this.deadline.until,
          phase,
        },
      });
  }
  private available() {
    return (
      current === this &&
      this.deadline.remaining() > 0 &&
      liveDisplay(this.source)
    );
  }
  private canPrepare() {
    return this.available() && !linkedViewBusy();
  }
  async open(): Promise<PreparationResult> {
    this.publish("choosing");
    const remaining = this.deadline.remaining();
    if (Number.isFinite(remaining))
      this.timer = setTimeout(() => this.end(), remaining);
    try {
      const track = await chooseDisplay(
        this.owner,
        () => this.end(),
        this.abort.signal,
        this.limits,
      );
      if (current !== this) {
        releaseDisplay(track);
        return this.end();
      }
      this.source = track;
      track.enabled = false;
      // Subscribe before the first snapshot. A change during the system
      // prompt can retire this capture before native approval returns.
      this.unsubscribe = subscribeSyncInvalidation((change) => {
        if (isDeviceSyncInvalidation(change, this.owner)) void this.refresh();
      });
      if (!(await this.refresh())) return this.end("devicesFailed");
      if (!this.canPrepare()) return this.end();
      if (this.control) {
        const { token, failure } = await authorizeDisplay(
          this.owner,
          this.peer,
          track,
        );
        if (failure) return this.end(failure);
        if (!this.canPrepare()) {
          void linkedInput.end(token);
          return this.end();
        }
        this.token = token;
        if (!(await this.refresh())) return this.end("devicesFailed");
        if (!this.canPrepare()) return this.end();
      }
      this.ready = true;
      this.publish("ready");
      return "ready";
    } catch {
      return this.end();
    }
  }
  // Offers, the picker and device events share a single roster read.
  // A change during a read requires one more snapshot before admission.
  private refresh(): Promise<boolean> {
    if (current !== this) return Promise.resolve(false);
    if (this.checking) {
      this.dirty = true;
      return this.checking;
    }
    this.checking = this.readMembership();
    return this.checking;
  }
  private async readMembership() {
    const deadline = linkedDeadline(10_000);
    try {
      do {
        this.dirty = false;
        const linked = await isLinkedDevice(this.owner, this.peer, deadline);
        if (current !== this) return false;
        if (!linked || !this.available()) {
          this.end(linked ? "prepareFailed" : "devicesFailed");
          return false;
        }
      } while (this.dirty);
      return true;
    } catch {
      this.end("devicesFailed");
      return false;
    } finally {
      this.checking = undefined;
    }
  }
  offer({ from, payload }: CallSignalEvent) {
    if (
      from !== this.peer ||
      !this.ready ||
      !this.source ||
      !payload.startsWith(LINKED_PREFIX) ||
      payload.length > 65536
    )
      return;
    if (!this.available()) {
      this.end();
      return;
    }
    let message;
    try {
      message = JSON.parse(payload.slice(LINKED_PREFIX.length));
    } catch {
      return;
    }
    if (message?.type === "stop") {
      const key = this.seen.get(message.id);
      if (key) confirmPreparedStop(this.owner, key);
      return;
    }
    if (
      linkedViewBusy() ||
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
    const key = Symbol();
    const session = new LinkedView(
      from,
      this.owner,
      true,
      ({ phase, control, route }) => {
        if (this.session !== session || current !== this) return;
        if (phase === "approve")
          void session.acceptPrepared(source, this.token, () => this.refresh());
        else if (phase === "connecting" || phase === "sharing")
          this.publish(phase, control, route);
        else if (phase === "ended" || phase === "failed") {
          this.session = undefined;
          this.publish("ready");
        }
      },
      {
        key,
        visitMinutes: this.limits.visitMinutes,
        valid: () => this.available(),
        retire: () => this.end(),
      },
    );
    if (!session.start()) return;
    this.seen.set(message.id, key);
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
  end(reason: PreparationEnd = "prepareFailed"): PreparationEnd {
    // Preserve the first local cause across late picker, roster and password replies.
    if (current !== this) return this.ended ?? reason;
    this.ended = reason;
    current = undefined;
    this.abort.abort();
    this.unsubscribe?.();
    clearTimeout(this.timer);
    this.session?.close();
    if (this.token) void linkedInput.end(this.token);
    if (this.source) releaseDisplay(this.source);
    usePreparedView.setState({ status: null });
    return reason;
  }
}
let current: Preparation | undefined;
export function prepareView(
  owner: string,
  peer: string,
  control = false,
  peerName?: string,
  limits: LinkedLimits = defaultLimits,
): Promise<PreparationResult> {
  if (
    !owner ||
    !peer ||
    current ||
    linkedViewBusy() ||
    !grantHours.includes(limits.windowHours) ||
    !sessionMinutes.includes(limits.visitMinutes)
  )
    return Promise.resolve("prepareFailed");
  current = new Preparation(owner, peer, control, peerName, { ...limits });
  return current.open();
}
export function pausePreparedInput() {
  current?.pauseInput();
}
export function revokePreparedView() {
  current?.end("cancelled");
}
export function prepareIncomingView(event: CallSignalEvent) {
  current?.offer(event);
}
