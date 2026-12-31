import {
  linkedInput,
  desktops,
  type SavedDesktop,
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
  saved?: boolean;
  route?: ViewState["route"];
  activeInput: boolean;
  controlPending?: boolean;
  control: boolean;
  peer: string;
  peerName?: string;
  disconnect?: () => void;
  until: number;
  phase: "choosing" | "ready" | "connecting" | "sharing";
};
export const usePreparedView = create<{
  status: Status | null;
  lostMembershipFor?: string;
}>(() => ({
  status: null,
}));

// A saved policy only advertises availability. Each visit requires native admission.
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
    private readonly saved?: SavedDesktop,
  ) {
    this.deadline = linkedDeadline(
      limits.windowHours === 0 ? Infinity : limits.windowHours * 3600000,
    );
  }
  private publish(
    phase: Status["phase"],
    activeInput = false,
    route?: ViewState["route"],
    controlPending = false,
  ) {
    // A click queued for a previous visit must not close the next one.
    // LinkedView.close checks the exact active instance before teardown.
    const visit = this.session;
    if (current === this)
      usePreparedView.setState({
        lostMembershipFor: undefined,
        status: {
          activeInput,
          ...(controlPending ? { controlPending: true } : {}),
          ...(this.saved ? { saved: true } : {}),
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
      (!!this.saved || liveDisplay(this.source))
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
      if (!this.saved) {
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
      }
      // Subscribe before the first snapshot. A change during the system
      // prompt can retire this capture before native approval returns.
      this.unsubscribe = subscribeSyncInvalidation((change) => {
        if (isDeviceSyncInvalidation(change, this.owner)) void this.refresh();
      });
      if (!(await this.refresh())) return this.end("devicesFailed");
      if (!this.canPrepare()) return this.end();
      if (this.control && this.source) {
        const { token, failure } = await authorizeDisplay(
          this.owner,
          this.peer,
          this.source,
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
    } catch (error) {
      return this.end(
        !this.source &&
          error instanceof DOMException &&
          error.name === "AbortError"
          ? "cancelled"
          : "prepareFailed",
      );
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
      (!this.source && !this.saved) ||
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
    const index = message.monitor ?? 0;
    if (
      !Number.isInteger(index) ||
      index < 0 ||
      index >= (this.saved?.count ?? 1)
    )
      return;
    const source = this.source;
    const key = Symbol();
    const session = new LinkedView(
      from,
      this.owner,
      true,
      ({ phase, control, route, controlPending }) => {
        if (this.session !== session || current !== this) return;
        if (phase === "approve") {
          if (source)
            void session.acceptPrepared(source, this.token, () =>
              this.refresh(),
            );
          else void session.acceptDesktop(index, () => this.refresh());
        } else if (phase === "connecting" || phase === "sharing")
          this.publish(phase, control, route, controlPending);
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
    // The settings promise has already completed for a ready grant. Let
    // the owning session explain why the banner disappeared, without
    // retaining peer identity or retrying the previous permission.
    usePreparedView.setState({
      status: null,
      lostMembershipFor:
        this.ready && reason === "devicesFailed" ? this.owner : undefined,
    });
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

export const useDesktopPolicy = create<{
  owner?: string;
  saved?: SavedDesktop;
  error?: boolean;
  revocation?: "pending" | "failed";
}>(() => ({}));
let policyEpoch = 0;
export function detachDesktop() {
  ++policyEpoch;
  usePreparedView.setState({ lostMembershipFor: undefined });
  useDesktopPolicy.setState({
    owner: undefined,
    revocation: undefined,
    saved: undefined,
    error: false,
  });
  revokePreparedView();
}
export async function desktopPolicy(
  owner: string,
  action: "restore" | "forget" | { peer: string; minutes: number },
) {
  const policy = useDesktopPolicy.getState();
  if (
    policy.owner === owner &&
    policy.revocation &&
    (action !== "forget" || policy.revocation === "pending")
  )
    return;
  const epoch = ++policyEpoch;
  if (action === "forget") {
    revokePreparedView();
    useDesktopPolicy.setState({ owner, revocation: "pending", error: false });
  }
  try {
    const saved =
      typeof action === "string"
        ? await desktops.saved(owner, action === "forget")
        : await desktops.remember(owner, action.peer, action.minutes);
    if (epoch !== policyEpoch) return;
    if (action === "forget" && saved) {
      useDesktopPolicy.setState({ owner, revocation: "failed" });
      return;
    }
    useDesktopPolicy.setState({
      revocation: undefined,
      owner,
      saved: saved ?? undefined,
      error: false,
    });
    if (!saved?.available || current || linkedViewBusy()) return;
    current = new Preparation(
      owner,
      saved.peer,
      true,
      undefined,
      { windowHours: 0, visitMinutes: saved.minutes },
      saved,
    );
    await current.open();
  } catch {
    if (epoch === policyEpoch)
      useDesktopPolicy.setState(
        action === "forget"
          ? { owner, revocation: "failed" }
          : { owner, error: true },
      );
  }
}
