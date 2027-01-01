import { captureDesktop } from "./desktopCapture";
import { create } from "zustand";
import { readWithDeadline } from "@/lib/readDeadline";
import { isLinuxDesktop, supportsLinkedInputHost } from "@/lib/platform";
import type { CallSignalEvent } from "@/lib/types";
import {
  LinkedControl,
  controlLabel,
  linkedDeadline,
  monitorSize,
} from "./linkedControl";
import {
  calls,
  linkedInput,
  type LinkedAction,
  type LinkedLimits,
  defaultLimits,
  sessionMinutes,
} from "@/lib/api/calls";
import { chat } from "@/lib/api/chat";
import { gatherComplete, hasSiteRelay } from "./calls";

// A distinct frame prefix keeps legacy call parsers and office mailboxes out
// of this live, ephemeral exchange. The authenticated sender comes from IPC.
export const LINKED_PREFIX = "linked-view/1 ";
const PRESENTATION_LIMIT_MS = 2000;
const SETUP_MS = 60_000;

type Phase =
  | "verify"
  | "waiting"
  | "approve"
  | "connecting"
  | "sharing"
  | "viewing"
  | "ended"
  | "failed";
export type HostApprovalFailure =
  "monitorRequired" | "hostControlFailed" | "prepareFailed";
export type ViewState = {
  monitors?: number;
  phase: Phase;
  endReason?:
    | HostApprovalFailure
    | "pickerCancelled"
    | "verifyFailed"
    | "peerEnded"
    | "connectionLost"
    | "setupExpired"
    | "visitExpired"
    | "relayUnreachable"
    | "relayQuota";
  videoFailure?: "playbackStopped" | "playerUnsupported";
  control?: boolean;
  controlPending?: boolean;
  choosingDisplay?: boolean;
  requested?: boolean;
  canChangeDisplay?: boolean;
  stream?: MediaStream;
  route?: "direct" | "mapped" | "turn";
};
type Visit = {
  peer: string;
  host: boolean;
  startedAt: number;
  endedAt: number;
  control: boolean;
  route?: ViewState["route"];
  outcome:
    | NonNullable<ViewState["videoFailure"] | ViewState["endReason"]>
    | "ended"
    | "failed";
};
export const useLinkedActivity = create<{ owner?: string; visits: Visit[] }>(
  () => ({ visits: [] }),
);

// An authenticated stop can arrive after WebRTC has already released input.
// Only the grant knows the wire ID. A cleared or evicted row cannot be restored.
const interrupted = new WeakMap<Visit, symbol>();
export function confirmPreparedStop(owner: string, key: symbol) {
  const state = useLinkedActivity.getState();
  if (state.owner !== owner) return;
  const row = state.visits.find((visit) => interrupted.get(visit) === key);
  if (!row) return;
  interrupted.delete(row);
  useLinkedActivity.setState({
    visits: state.visits.map((visit) =>
      visit === row ? { ...visit, outcome: "peerEnded" } : visit,
    ),
  });
}

export function clearLinkedActivity(owner: string) {
  if (useLinkedActivity.getState().owner === owner)
    useLinkedActivity.setState({ owner: undefined, visits: [] });
}

const slot: {
  active?: LinkedView;
  pending?: { peer: string; id: string; cancel: () => void };
} = {};

export function dispatchLinkedView({ from, payload }: CallSignalEvent) {
  if (!payload.startsWith(LINKED_PREFIX)) return false;
  if (slot.active?.peer === from && payload.length <= 65536)
    slot.active.receive(payload.slice(LINKED_PREFIX.length));
  else if (slot.pending?.peer === from && payload.length <= 65536) {
    try {
      const msg = JSON.parse(payload.slice(LINKED_PREFIX.length));
      if (msg?.id === slot.pending.id && msg.type === "stop")
        slot.pending.cancel();
    } catch {
      // Malformed frames have no authority over a pending visit.
    }
  }
  return true;
}

export function stopLinkedView() {
  slot.pending?.cancel();
  slot.active?.close("ended", false);
  useLinkedActivity.setState({ owner: undefined, visits: [] });
}

const registrations = new WeakMap<
  MediaStreamTrack,
  Awaited<ReturnType<typeof linkedInput.watch>>
>();

export async function authorizeDisplay(
  owner: string,
  peer: string,
  track: MediaStreamTrack,
) {
  // Keep native errors local. Both host approval paths use the same recovery hints.
  try {
    monitorSize(track);
  } catch {
    return { failure: "monitorRequired" } as const;
  }
  const registration = registrations.get(track);
  if (registration) {
    try {
      const token = await linkedInput.authorize(
        owner,
        peer,
        registration.generation,
      );
      return { token } as const;
    } catch {
      // Authentication may have been cancelled or the display may have changed.
    }
  }
  return { failure: "hostControlFailed" } as const;
}
// A disabled picker track is intentionally idle between visits. A muted
// track has lost its source, even if the browser has not dispatched mute.
export function liveDisplay(
  track?: MediaStreamTrack,
): track is MediaStreamTrack {
  return track?.readyState === "live" && !track.muted;
}

export function releaseDisplay(track: MediaStreamTrack) {
  track.onended = track.onmute = null;
  track.stop();
  registrations.get(track)?.release();
  registrations.delete(track);
}
// Only tag cancellation at the picker boundary. A subsequent observer or
// authorization failure can also be an AbortError. NotAllowedError can mean
// either dismissal or a permission restriction, so keep neutral recovery.
export class DisplayPickerCancelled extends Error {}

async function pickDisplay(signal: AbortSignal) {
  let capture: MediaStream;
  try {
    capture = await navigator.mediaDevices.getDisplayMedia({
      audio: false,
      video: { frameRate: { max: 15 } },
    });
  } catch (error) {
    if (error instanceof DOMException && error.name === "AbortError")
      throw new DisplayPickerCancelled();
    throw error;
  }
  const [track] = capture.getVideoTracks();
  // WebKitGTK can omit displaySurface for its single portal selection.
  // This exception is only for viewing. It never supplies monitor identity.
  const surface = track?.getSettings().displaySurface;
  const supported =
    surface === "monitor" ||
    surface === "window" ||
    (surface === undefined && isLinuxDesktop());
  if (
    signal.aborted ||
    capture.getTracks().length !== 1 ||
    !liveDisplay(track) ||
    !supported
  ) {
    capture.getTracks().forEach((t) => t.stop());
    throw new Error("Unsupported capture");
  }
  return track;
}

export async function chooseDisplay(
  owner: string,
  stop: () => void,
  signal: AbortSignal,
  limits: LinkedLimits = defaultLimits,
) {
  const track = await pickDisplay(signal);
  if (signal.aborted || !liveDisplay(track)) {
    track.stop();
    throw new Error("Capture retired");
  }
  track.onended = track.onmute = stop;
  if (supportsLinkedInputHost()) {
    let retired = false;
    const cancel = () => track.stop();
    signal.addEventListener("abort", cancel, { once: true });
    try {
      const registration = await linkedInput.watch(
        owner,
        () => {
          retired = true;
          stop();
        },
        limits,
      );
      if (signal.aborted || retired || !liveDisplay(track)) {
        registration.release();
        throw new Error("Capture retired");
      }
      registrations.set(track, registration);
    } catch (error) {
      if (!signal.aborted) track.stop();
      throw error;
    } finally {
      signal.removeEventListener("abort", cancel);
    }
  }
  return track;
}

export function linkedViewBusy() {
  return !!slot.active;
}

export async function isLinkedDevice(
  owner: string,
  peer: string,
  deadline = linkedDeadline(10_000),
) {
  const remaining = deadline.remaining();
  if (remaining <= 0) return false;
  const devices = await readWithDeadline(
    () => chat.getDeviceSyncStatus(owner),
    remaining,
  );
  // A suspended WebView may deliver the native reply before its overdue timer.
  return deadline.remaining() > 0 && devices.some((d) => d.device_id === peer);
}

export class LinkedView {
  private readonly abort = new AbortController();
  private pc?: RTCPeerConnection;
  private capture?: MediaStreamTrack;
  private receivedVideo?: MediaStreamTrack;
  private player?: HTMLVideoElement;
  private frameHandle?: number;
  private presentationDeadline = 0;
  private presented = false;
  private relayQuota = false;
  private videoFailure?: ViewState["videoFailure"];
  private timer?: ReturnType<typeof setTimeout>;
  private deadline?: ReturnType<typeof linkedDeadline>;
  private id = "";
  private offer = "";
  private monitors = 1;
  private awaitingAnswer = false;
  private visitMinutes: LinkedLimits["visitMinutes"] =
    defaultLimits.visitMinutes;
  private control?: LinkedControl;
  private enabled = false;
  private waitingForControl = false;
  private requested = false;
  private localToken?: string;
  private stream?: MediaStream;
  private startedAt?: number;
  private hadControl = false;
  private route?: ViewState["route"];
  private phase: Phase = "waiting";

  constructor(
    readonly peer: string,
    private owner: string,
    private host: boolean,
    private update: (state: ViewState) => void,
    private readonly prepared?: {
      key: symbol;
      visitMinutes?: LinkedLimits["visitMinutes"];
      valid(): boolean;
      retire(): void;
    },
    private readonly requestInput = false,
    private readonly monitor = 0,
  ) {
    this.visitMinutes = prepared?.visitMinutes ?? defaultLimits.visitMinutes;
  }

  watchRecovery(cancel: () => void) {
    const pending = { peer: this.peer, id: this.id, cancel };
    slot.pending?.cancel();
    slot.pending = pending;
    return () => {
      if (slot.pending === pending) slot.pending = undefined;
    };
  }

  start() {
    if (slot.active || this.abort.signal.aborted) return false;
    slot.pending?.cancel();
    slot.active = this;
    this.limit(SETUP_MS);
    if (!this.host) {
      if (this.requestInput) {
        this.publish("verify");
        return true;
      }
      this.id = crypto.randomUUID();
      this.publish("connecting");
      void this.negotiate().catch(() => this.close("failed"));
    }
    return true;
  }

  async verify() {
    if (!this.current() || this.phase !== "verify") return;
    this.publish("connecting");
    try {
      await linkedInput.verifyController(this.owner, this.peer);
    } catch {
      return this.close("failed", false, "verifyFailed");
    }
    try {
      if (!this.current()) return;
      this.id = crypto.randomUUID();
      await this.negotiate();
    } catch {
      this.close("failed");
    }
  }
  input(action: LinkedAction) {
    if (!this.enabled || this.phase !== "viewing" || !this.current()) return;
    // A mute can precede delivery of its event. Never operate a stale picture.
    if (!this.hasVideo()) return this.playbackFailed();
    if (this.presented && !this.player?.paused) this.control?.send(action);
  }
  private hasVideo() {
    return (
      this.receivedVideo?.readyState === "live" && !this.receivedVideo.muted
    );
  }
  private bind(
    channel: RTCDataChannel,
    track?: MediaStreamTrack,
    token?: string,
  ) {
    if (
      !this.current() ||
      this.control ||
      channel.label !== controlLabel(this.id) ||
      !channel.ordered ||
      (this.host && (!track || !token || !this.requested))
    ) {
      channel.close();
      return;
    }
    this.waitingForControl = true;
    this.control = new LinkedControl(
      channel,
      this.id,
      track && token
        ? { track, token, owner: this.owner, peer: this.peer }
        : undefined,
      () => this.current(),
      () => {
        if (!this.current()) return;
        this.enabled = true;
        this.publish(this.phase, this.stream);
      },
      (reason) => {
        if (!this.current()) return;
        if (this.host) this.close("failed", true, reason);
        else this.pauseInput();
      },
    );
  }
  pauseInput() {
    // A negotiated data channel can arrive after the host downgraded.
    this.requested = false;
    this.waitingForControl = false;
    this.control?.close();
    this.stopPresentation();
    this.enabled = false;
    if (this.localToken) void linkedInput.end(this.localToken);
    this.localToken = undefined;
    this.publish(this.phase, this.stream);
  }
  private publish(
    phase: Phase,
    stream?: MediaStream,
    endReason?: ViewState["endReason"],
  ) {
    this.phase = phase;
    this.stream = stream;
    if (phase === "viewing" && this.enabled && this.frameHandle === undefined) {
      if (this.player && this.player.srcObject !== stream)
        return this.playbackFailed();
      if (!this.watchPresentation())
        return this.playbackFailed("playerUnsupported");
    }
    const connected = phase === "sharing" || phase === "viewing";
    const control =
      this.enabled &&
      ((phase === "viewing" && this.presented) || phase === "sharing");
    if (connected) this.startedAt ??= Date.now();
    if (control) this.hadControl = true;
    this.update({
      phase,
      stream,
      ...(endReason && { endReason }),
      ...(phase === "connecting" &&
        this.choosingDisplay && { choosingDisplay: true }),
      ...(this.videoFailure && { videoFailure: this.videoFailure }),
      ...(this.route && connected ? { route: this.route } : {}),
      ...(control ? { control: true } : {}),
      // Consent can precede a channel or the first verified presentation.
      // Pending is display-only: it must never enable input or clipboard.
      ...(!control &&
      (connected || (this.host && phase === "connecting")) &&
      this.waitingForControl
        ? { controlPending: true }
        : {}),
      ...(phase === "sharing" && this.canChangeDisplay()
        ? { canChangeDisplay: true }
        : {}),
      ...(connected && this.monitors > 1 ? { monitors: this.monitors } : {}),
      ...(phase === "approve" && this.requested ? { requested: true } : {}),
    });
  }

  private limit(ms: number) {
    clearTimeout(this.timer);
    this.deadline = linkedDeadline(ms);
    if (Number.isFinite(ms)) this.timer = setTimeout(() => this.expire(), ms);
  }

  private expire() {
    if (this.phase === "sharing" || this.phase === "viewing")
      this.close("ended", true, "visitExpired");
    else this.close("failed", true, "setupExpired");
  }

  private captureValid() {
    return (
      (!this.capture || liveDisplay(this.capture)) &&
      (!this.prepared || this.prepared.valid())
    );
  }

  private current() {
    if (slot.active !== this) return false;
    // The existing control heartbeat reaches this gate even during a drag
    // with no new pointer events. A live track alone cannot prove playback.
    if (
      this.frameHandle !== undefined &&
      (performance.now() >= this.presentationDeadline ||
        this.player?.srcObject !== this.stream)
    ) {
      this.playbackFailed();
      return false;
    }
    if (!this.deadline?.remaining()) {
      this.expire();
      return false;
    }
    if (this.captureValid()) return true;
    this.close();
    return false;
  }

  private send(type: string, sdp?: string) {
    return calls.signal(
      this.peer,
      LINKED_PREFIX +
        JSON.stringify({
          id: this.id,
          type,
          sdp,
          ...(type === "offer" && this.monitor
            ? { monitor: this.monitor }
            : {}),
          ...(type === "answer" && this.monitors > 1
            ? { monitors: this.monitors }
            : {}),
          ...(type === "answer" &&
          this.visitMinutes !== defaultLimits.visitMinutes
            ? { visitMinutes: this.visitMinutes }
            : {}),
        }),
    );
  }

  receive(raw: string) {
    if (!this.current()) return;
    let msg;
    try {
      msg = JSON.parse(raw);
    } catch {
      return;
    }
    if (typeof msg?.id !== "string" || !/^[a-f0-9-]{36}$/.test(msg.id)) return;
    if (
      !this.host &&
      this.phase === "viewing" &&
      msg.id === this.id &&
      msg.type === "interrupted" &&
      msg.sdp === undefined
    )
      return this.close("failed", false, "connectionLost");
    if (msg.id === this.id && msg.type === "stop")
      return this.close("ended", false, "peerEnded");
    if (typeof msg.sdp !== "string" || !msg.sdp) return;
    if (this.host && this.phase === "waiting" && msg.type === "offer") {
      this.id = msg.id;
      this.offer = msg.sdp;
      this.requested = /^m=application [1-9]/m.test(this.offer);
      this.publish("approve");
    } else if (
      !this.host &&
      this.awaitingAnswer &&
      msg.id === this.id &&
      msg.type === "answer"
    ) {
      const count = msg.monitors ?? 1;
      if (!Number.isInteger(count) || count <= this.monitor || count > 8)
        return this.close("failed");
      this.monitors = count;
      if (msg.visitMinutes !== undefined) {
        if (!sessionMinutes.includes(msg.visitMinutes))
          return this.close("failed");
        this.visitMinutes = msg.visitMinutes;
      }
      this.awaitingAnswer = false;
      void this.pc
        ?.setRemoteDescription({ type: "answer", sdp: msg.sdp })
        .catch(() => this.close("failed"));
    }
  }

  private choosingDisplay = false;
  // Call synchronously from the host's approval gesture for the system picker.
  async approve(control = false) {
    if (!this.current() || this.phase !== "approve") return;
    this.waitingForControl = control && this.requested;
    this.choosingDisplay = true;
    this.publish("connecting");
    try {
      const track = await chooseDisplay(
        this.owner,
        () => this.close("ended"),
        this.abort.signal,
      );
      if (!this.current()) {
        releaseDisplay(track);
        return;
      }
      this.choosingDisplay = false;
      this.capture = track;
      this.publish("connecting");
      if (control && this.requested) {
        const { token, failure } = await authorizeDisplay(
          this.owner,
          this.peer,
          track,
        );
        // The host can switch to view only while system authorization is
        // outstanding. A late grant must never re-enable input.
        if (!this.current() || !this.requested) {
          if (token) void linkedInput.end(token);
          if (!this.current()) return;
        } else if (failure) return this.close("failed", true, failure);
        else this.localToken = token;
      }
      await this.negotiate(track, this.localToken);
    } catch (error) {
      if (error instanceof DisplayPickerCancelled)
        return this.close("ended", true, "pickerCancelled");
      this.close("failed", true, this.capture ? undefined : "prepareFailed");
    }
  }

  private switching = false;

  // The local host may replace an attended, view-only track. The desktop
  // observer and the deadline still belong to this same visit.
  private canChangeDisplay() {
    return !!(
      this.host &&
      this.capture &&
      !this.prepared &&
      !this.localToken &&
      !this.enabled &&
      this.phase === "sharing" &&
      this.current() &&
      this.pc?.getTransceivers()[0]?.sender
    );
  }
  async changeDisplay() {
    const previous = this.capture;
    if (!previous || this.switching || !this.canChangeDisplay()) return;
    const sender = this.pc?.getTransceivers()[0]?.sender;
    if (!sender) return;
    this.switching = true;
    let next: MediaStreamTrack | undefined;
    const abort = () => {
      if (next) {
        releaseDisplay(next);
        next = undefined;
      }
    };
    try {
      next = await pickDisplay(this.abort.signal);
      if (!this.current() || !liveDisplay(next)) return;
      this.abort.signal.addEventListener("abort", abort, { once: true });
      next.onended = next.onmute = () => this.close("ended");
      await sender.replaceTrack(next);
      if (!this.current()) return;
      if (!liveDisplay(next)) return this.close("ended");
      const observer = registrations.get(previous);
      registrations.delete(previous);
      if (observer) registrations.set(next, observer);
      this.capture = next;
      next = undefined;
      releaseDisplay(previous);
      return true;
    } catch {
      // Cancelling the picker or rejecting replaceTrack leaves the old source live.
      return this.current() &&
        this.capture === previous &&
        liveDisplay(previous)
        ? false
        : undefined;
    } finally {
      this.abort.signal.removeEventListener("abort", abort);
      abort();
      this.switching = false;
    }
  }

  async acceptDesktop(index: number, refresh: () => Promise<boolean>) {
    if (!this.current() || this.phase !== "approve" || !this.prepared) return;
    this.publish("connecting");
    try {
      if (!(await refresh()) || !this.current()) return this.close("failed");
      const opened = await captureDesktop(
        this.owner,
        this.peer,
        index,
        this.visitMinutes,
        this.abort.signal,
        () => this.close("failed"),
      );
      if (!this.current()) return;
      this.capture = opened.track;
      this.monitors = opened.count;
      await this.negotiate(opened.track, opened.token, refresh);
    } catch {
      this.close("failed");
    }
  }

  // The host retains the disabled original. Each connection owns only its clone.
  async acceptPrepared(
    source: MediaStreamTrack,
    token: string | undefined,
    refreshMembership: () => Promise<boolean>,
  ) {
    if (!this.current() || this.phase !== "approve") return;
    this.waitingForControl = !!token && this.requested;
    this.publish("connecting");
    try {
      const track = (this.capture = source.clone());
      track.enabled = false;
      track.onended = track.onmute = () => {
        if (slot.active === this) this.prepared?.retire();
      };
      await this.negotiate(track, token, refreshMembership);
    } catch {
      this.close("failed");
    }
  }

  private async negotiate(
    track?: MediaStreamTrack,
    token?: string,
    refreshMembership = () => isLinkedDevice(this.owner, this.peer),
  ) {
    // Prepared grants belong to the preparation and do not set localToken.
    // A view-only offer must remain view only even with a prepared grant.
    if (this.host) this.waitingForControl = !!token && this.requested;
    if (!(await refreshMembership())) throw new Error("Device unavailable");
    if (!this.current()) return;
    const iceServers = await calls.iceServers(this.owner);
    if (!this.current()) return;
    const pc = (this.pc = new RTCPeerConnection({ iceServers }));
    // One TURN allocation can fail while another route still works.
    // Keep only the failure category. A STUN error can also carry code 701.
    let relayUnreachable = false;
    pc.onicecandidateerror = ({ errorCode, url }) => {
      if (errorCode === 701 && /^turns?:/i.test(url)) relayUnreachable = true;
      if (errorCode === 486) this.relayQuota = true;
    };
    pc.onconnectionstatechange = () => {
      if (!this.current()) return;
      if (
        pc.connectionState === "disconnected" ||
        pc.connectionState === "failed"
      )
        this.close("failed", true, "connectionLost");
      else if (pc.connectionState === "closed") this.close("ended");
      else if (
        this.host &&
        this.phase === "connecting" &&
        pc.connectionState === "connected"
      ) {
        this.limit(
          this.visitMinutes === 0 ? Infinity : this.visitMinutes * 60_000,
        );
        this.publish("sharing");
        void this.initialRoute();
      }
    };
    if (track) {
      pc.ondatachannel = ({ channel }) => {
        if (!token || !this.requested) {
          channel.close();
          return;
        }
        this.bind(channel, track, token);
      };
      await pc.setRemoteDescription({ type: "offer", sdp: this.offer });
      if (!this.current()) return;
      const [video] = pc.getTransceivers();
      if (
        pc.getTransceivers().length !== 1 ||
        video.receiver.track.kind !== "video"
      )
        throw new Error("Invalid offer");
      video.direction = "sendonly";
      await video.sender.replaceTrack(track);
      if (!this.current()) return;
      await pc.setLocalDescription(await pc.createAnswer());
    } else {
      pc.ontrack = ({ track }) => {
        if (!this.current() || track.kind !== "video") return;
        if (this.receivedVideo) return this.close("failed");
        this.receivedVideo = track;
        track.onended = () => this.close("ended");
        track.onmute = () => {
          if (this.phase === "viewing") this.playbackFailed();
        };
        this.publish("connecting", new MediaStream([track]));
      };
      pc.addTransceiver("video", { direction: "recvonly" });
      if (this.requestInput)
        this.bind(
          pc.createDataChannel(controlLabel(this.id), { ordered: true }),
        );
      await pc.setLocalDescription(await pc.createOffer());
    }
    if (!this.current()) return;
    let sdp: string;
    try {
      sdp = await gatherComplete(
        pc,
        this.abort.signal,
        hasSiteRelay(iceServers),
      );
    } catch (error) {
      if (!this.relayQuota && !relayUnreachable) throw error;
      this.close(
        "failed",
        true,
        this.relayQuota ? "relayQuota" : "relayUnreachable",
      );
      return;
    }
    if (!this.current()) return;
    if (!(await refreshMembership())) throw new Error("Device unavailable");
    if (!this.current()) return;
    if (track) {
      if (track.readyState !== "live") throw new Error("Capture ended");
      track.enabled = true;
    }
    this.awaitingAnswer = !track;
    await this.send(track ? "answer" : "offer", sdp);
  }

  playbackFailed(reason: ViewState["videoFailure"] = "playbackStopped") {
    if (slot.active !== this) return;
    this.videoFailure = reason;
    this.close("failed");
  }

  private watchPresentation() {
    const player = this.player;
    if (!player?.requestVideoFrameCallback || !player.cancelVideoFrameCallback)
      return false;
    this.presentationDeadline = performance.now() + PRESENTATION_LIMIT_MS;
    const next: VideoFrameRequestCallback = (_, frame) => {
      if (this.player !== player || this.frameHandle === undefined) return;
      const now = performance.now();
      // Chromium can report a presentation fractionally ahead of now.
      // Tolerate sub-ms rounding without granting any extra input lifetime.
      const age = now - frame.presentationTime;
      if (
        now >= this.presentationDeadline ||
        !(age > -1 && age < PRESENTATION_LIMIT_MS) ||
        player.srcObject !== this.stream
      )
        return this.playbackFailed();
      const first = !this.presented;
      this.presented = true;
      this.presentationDeadline =
        Math.min(frame.presentationTime, now) + PRESENTATION_LIMIT_MS;
      this.frameHandle = player.requestVideoFrameCallback(next);
      if (first) this.publish("viewing", this.stream);
    };
    this.frameHandle = player.requestVideoFrameCallback(next);
    return true;
  }

  private stopPresentation() {
    if (this.frameHandle !== undefined)
      this.player?.cancelVideoFrameCallback(this.frameHandle);
    this.frameHandle = undefined;
    this.player = undefined;
    this.presented = false;
  }

  firstFrame(stream: MediaStream, player?: HTMLVideoElement) {
    if (
      this.current() &&
      !this.host &&
      this.phase === "connecting" &&
      this.stream === stream
    ) {
      if (!this.hasVideo()) return this.playbackFailed();
      if (this.requestInput) this.player = player;
      this.limit(
        this.visitMinutes === 0 ? Infinity : this.visitMinutes * 60_000,
      );
      this.publish("viewing", stream);
      void this.initialRoute();
    }
  }

  // Sample once per visit. WebRTC handles congestion within the route budget.
  private async configureVideo(sender: RTCRtpSender, relay: boolean) {
    try {
      const params = sender.getParameters();
      if (params.encodings.length !== 1) return;
      const encoding = params.encodings[0];
      encoding.maxBitrate = Math.min(
        encoding.maxBitrate ?? Infinity,
        relay ? 2000000 : 4000000,
      );
      encoding.maxFramerate = Math.min(
        encoding.maxFramerate ?? Infinity,
        relay ? 10 : 15,
      );
      params.degradationPreference = "balanced";
      await sender.setParameters(params);
    } catch {
      // Unsupported sender controls must not interrupt a working screen.
    }
  }

  private async initialRoute() {
    try {
      const stats = await this.pc?.getStats();
      if (
        !stats ||
        !this.current() ||
        (this.phase !== "viewing" && this.phase !== "sharing")
      )
        return;
      for (const row of stats.values()) {
        if (row.type !== "transport" || !row.selectedCandidatePairId) continue;
        const pair = stats.get(row.selectedCandidatePairId);
        const local = stats.get(pair?.localCandidateId)?.candidateType;
        const remote = stats.get(pair?.remoteCandidateId)?.candidateType;
        if (!local || !remote) continue;
        this.route =
          local === "relay" || remote === "relay"
            ? "turn"
            : [local, remote].some(
                  (type) => type === "srflx" || type === "prflx",
                )
              ? "mapped"
              : "direct";
        this.publish(this.phase, this.stream);
        if (this.host && this.current()) {
          const sender = this.pc?.getTransceivers()[0]?.sender;
          if (sender) await this.configureVideo(sender, this.route === "turn");
        }
        return;
      }
    } catch {
      // Older WebViews may omit selected-pair statistics.
    }
  }

  close(
    phase: "ended" | "failed" = "ended",
    notify = true,
    endReason?: ViewState["endReason"],
  ) {
    if (slot.active !== this) return;
    slot.active = undefined;
    clearTimeout(this.timer);
    this.abort.abort();
    this.stopPresentation();
    this.control?.close();
    if (this.localToken) void linkedInput.end(this.localToken);
    // A peer stop or timeout can win the race with a pending mute event.
    // Check before stop() itself marks the visit track ended.
    if (!this.captureValid()) this.prepared?.retire();
    if (this.capture) releaseDisplay(this.capture);
    if (this.receivedVideo) {
      this.receivedVideo.onended = this.receivedVideo.onmute = null;
      this.receivedVideo.stop();
      this.receivedVideo = undefined;
    }
    if (this.pc) this.pc.onicecandidateerror = null;
    if (
      this.relayQuota &&
      this.phase === "connecting" &&
      (endReason === "connectionLost" || endReason === "setupExpired")
    )
      endReason = "relayQuota";
    this.pc?.close();
    if (this.startedAt !== undefined) {
      // Project only completed visit metadata. Never retain a stream or session handle.
      const visit: Visit = {
        peer: this.peer,
        host: this.host,
        startedAt: this.startedAt,
        endedAt: Date.now(),
        control: this.hadControl,
        route: this.route,
        outcome: this.videoFailure ?? endReason ?? phase,
      };
      if (this.prepared && visit.outcome === "connectionLost")
        interrupted.set(visit, this.prepared.key);
      useLinkedActivity.setState(({ owner, visits }) => ({
        owner: this.owner,
        visits:
          owner === this.owner ? [visit, ...visits.slice(0, 19)] : [visit],
      }));
    }
    this.publish(phase, undefined, endReason);
    if (notify && this.id) {
      const interruptedVisit =
        this.prepared &&
        this.startedAt !== undefined &&
        endReason === "connectionLost";
      void this.send(interruptedVisit ? "interrupted" : "stop").catch(() => {});
    }
  }
}
