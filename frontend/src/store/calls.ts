import { acceptedCallHistory } from "./directCallHistory";
import { lacksSystemWindowPicker } from "@/lib/platform";
import { callWhiteboard, WHITEBOARD_CHANNEL } from "./callWhiteboard";
import { useGroupVoice } from "./groupVoice";
import { create } from "zustand";
import { monitorCallQuality } from "./groupVoice/quality";
import { calls, privacy } from "@/lib/api";
import { errorKind, errorMessage } from "@/lib/error";
import { useAuth } from "@/store/auth";
import { useSettings } from "@/store/settings";
import { rosterProjection } from "@/lib/rosterProjection";
import type { CallSignalEvent, PeerInfo } from "@/lib/types";

/**
 * 1:1 voice/video calling over WebRTC, signaled across the mesh (see lib/api `calls`).
 *
 * Site-managed ICE servers are optional. ICE is NON-trickle: we wait for native
 * gathering to finish and bundle all candidates into the one offer/answer, so each
 * call is just a couple of signaling sends rather than a Noise dial per candidate.
 *
 * Security: the media leg is DTLS-SRTP (mandatory in WebRTC), but that only protects bytes
 * in flight. Its MITM resistance rests on the DTLS fingerprint (carried inside the SDP)
 * arriving over an AUTHENTICATED channel. The backend binds every inbound signal's `from`
 * to the Noise-authenticated peer identity, and we only ever `setRemoteDescription` with an
 * SDP whose `from` matches the call's peer — so the fingerprint we trust is the real peer's.
 */

type ByeReason = "hangup" | "decline" | "busy" | "failed";

// Reserved SCTP stream for peers that explicitly agree in offer and answer.
const BOARD_STREAM_ID = 2;

type Signal =
  | {
      callId: string;
      kind: "offer";
      sdp: string;
      name: string;
      video: boolean;
      acknowledgeRing?: boolean;
      selectBeforeMedia?: boolean;
      whiteboardStream?: number;
    }
  | { callId: string; kind: "ringing"; pickup?: "request" | "grant" }
  | { callId: string; kind: "answer"; sdp: string; whiteboardStream?: number }
  | {
      callId: string;
      kind: "bye";
      reason: ByeReason;
      callsDisabled?: boolean;
      answeredElsewhere?: boolean;
    };

function parseSignal(payload: string): Signal | null {
  let value: unknown;
  try {
    value = JSON.parse(payload);
  } catch {
    return null;
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const msg = value as Record<string, unknown>;
  if (
    "protocol" in msg ||
    typeof msg.callId !== "string" ||
    !msg.callId ||
    msg.callId.length > 128
  )
    return null;
  if (msg.kind === "offer") {
    return typeof msg.sdp === "string" &&
      typeof msg.name === "string" &&
      typeof msg.video === "boolean"
      ? (msg as unknown as Signal)
      : null;
  }
  if (
    msg.kind === "ringing" &&
    (msg.pickup === undefined ||
      msg.pickup === "request" ||
      msg.pickup === "grant")
  )
    return msg as unknown as Signal;
  if (msg.kind === "answer")
    return typeof msg.sdp === "string" ? (msg as unknown as Signal) : null;
  if (msg.kind === "bye")
    return msg.reason === "hangup" ||
      msg.reason === "decline" ||
      msg.reason === "busy" ||
      msg.reason === "failed"
      ? (msg as unknown as Signal)
      : null;
  return null;
}

export type CallPhase =
  "idle" | "outgoing" | "incoming" | "connecting" | "connected" | "ended";

export interface CallTarget {
  name: string;
  /** The account being called (for the glyph + display). */
  accountId: string;
  /** Discovered devices for this account. Up to 64 distinct devices can ring per call. */
  deviceIds: string[];
}

export type CallFailureKind = "runtime" | "capture" | "connection" | "timeout";

interface CallState {
  phase: CallPhase;
  remoteRinging: boolean;
  peerId: string | null;
  peerAccountId: string | null;
  peerName: string;
  callId: string | null;
  /** Whether this call was placed as a VIDEO call (vs a voice-only call). */
  video: boolean;
  localStream: MediaStream | null;
  remoteStream: MediaStream | null;
  sharedWindow: MediaStream | null;
  reconnecting: boolean;
  windowShareAvailable: boolean;
  windowShareBusy: boolean;
  windowShareError:
    | "windowRequired"
    | "shareNotStarted"
    | "shareFailed"
    | "restoreFailed"
    | null;
  micOn: boolean;
  camOn: boolean;
  /** Whether the LOCAL capture has a video track (false = audio-only fallback). */
  hasVideo: boolean;
  /** A terminal note for the UI (e.g. "declined", "busy", or an error), shown then cleared. */
  endedReason: string | null;
  error: string | null;
  failureKind: CallFailureKind | null;
  /** Explicit outgoing intent; presentation must re-resolve routes before retrying. */
  retryTarget: {
    target: CallTarget;
    video: boolean;
    owner: string;
    generation: number;
  } | null;

  startCall: (
    target: CallTarget,
    video: boolean,
    currentDeviceIds?: (accountId: string) => string[],
  ) => Promise<void>;
  accept: () => Promise<void>;
  decline: () => void;
  hangup: () => void;
  toggleMic: () => void;
  toggleCam: () => void;
  startWindowShare: () => Promise<void>;
  stopWindowShare: () => Promise<void>;
  onSignal: (e: CallSignalEvent, peerAccountId?: string | null) => void;
  /** Dismiss the transient end-of-call note (declined / busy / failed). */
  clearEnded: () => void;
  /** Stop capture + tear down any active call (called on logout). */
  teardown: () => void;
}

// Non-reactive engine handles (one call at a time), kept out of store state so they don't
// trigger re-renders and so we never serialize a live RTCPeerConnection.
let pc: RTCPeerConnection | null = null;
let stopQuality: (() => void) | undefined;
let callPreparation: AbortController | null = null;
// Each incoming offer owns a distinct binding. Accept transfers that same object
// to the connection and retained snapshot, so a later ringing offer cannot rebind it.
type IncomingPeer = { deviceId: string; accountId: string | null };
let boardPeer: IncomingPeer | null = null;
let pendingOffer: {
  sdp: string;
  video: boolean;
  peer: IncomingPeer;
  selectBeforeMedia: boolean;
  negotiatedBoard: boolean;
} | null = null;
let connectTimer: ReturnType<typeof setTimeout> | null = null;
/** While an OUTGOING call is ringing, the devices still being rung (we offered to all of the
 * account's devices). Emptied once one answers (it becomes the locked `peerId`) or the call
 * ends. Always empty for an incoming call. */
let ringingPeers: string[] = [];
let outgoingOffered = false;
let refreshRingingDevices: (() => void) | null = null;

/** Called only when the chat runtime publishes a changed, owner-checked roster. */
export function observeCallPeerRoster(peers: readonly PeerInfo[]) {
  refreshRingingDevices?.();
  for (const peer of [pendingOffer?.peer, boardPeer]) {
    if (!peer || peer.accountId) continue;
    const account = rosterProjection(peers).accountForDevice(peer.deviceId);
    if (!account) continue;
    peer.accountId = account;
    if (useCalls.getState().peerId === peer.deviceId) {
      useCalls.setState({ peerAccountId: account });
    }
    if (peer === boardPeer) callWhiteboard.bindPeerAccount(account);
  }
}

const CONNECT_TIMEOUT_MS = 20_000;
// Selection crosses the return route twice before the answer can start ICE.
const PICKUP_TIMEOUT_MS = 45_000;
// Two bounded relay submissions with one directory renewal between them.
const ANSWER_PUBLICATION_TIMEOUT_MS = 30_000;
const PICKUP_RETRY_MS = 6_000;
// Two bounded submissions, directory renewal and a return receipt on a cold route.
const OFFER_DELIVERY_TIMEOUT_MS = 45_000;
// Allow one office directory renewal before retrying an unacknowledged offer.
const OFFER_RETRY_MS = 6_000;
// Same enrollment budget as the node account device index.
const MAX_RINGING_DEVICES = 64;
const MAX_PICKUP_ATTEMPTS = 3;

function initialRingingDevices(devices: string[]): string[] {
  const unique = new Set<string>();
  for (const device of devices) {
    unique.add(device);
    if (unique.size === MAX_RINGING_DEVICES) break;
  }
  return [...unique];
}

function send(target: string, msg: Signal): Promise<void> {
  return calls.signal(target, JSON.stringify(msg)).catch(() => {});
}

/** Stop every track of a stream (releases the camera/mic). */
function stopStream(s: MediaStream) {
  for (const t of s.getTracks()) t.stop();
}

/** Acquire mic + camera, falling back to audio-only (e.g. no camera, or a webview whose
 * getUserMedia can't open video). Throws only if even audio can't be captured. */
async function getLocalMedia(
  video: boolean,
  signal: AbortSignal,
): Promise<{ stream: MediaStream; hasVideo: boolean }> {
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: true,
      video,
    });
    return { stream, hasVideo: stream.getVideoTracks().length > 0 };
  } catch (error) {
    if (signal.aborted) throw error;
    // Fall back to audio-only (no camera, or a webview that can't open video).
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    return { stream, hasVideo: false };
  }
}

export function hasSiteRelay(servers?: readonly RTCIceServer[]): boolean {
  return (
    Array.isArray(servers) &&
    servers.some((server) =>
      [server.urls].flat().some((url) => /^turns?:/i.test(url)),
    )
  );
}

/** A TURN allocation can be usable while an unrelated interface is still
 * gathering. Keep waiting for native completion unless SDP contains a relay. */
export function gatherComplete(
  conn: RTCPeerConnection,
  signal: AbortSignal,
  allowSiteRelay = false,
): Promise<string> {
  return new Promise((resolve, reject) => {
    let settled = false;
    let allowRelaySnapshot = false;
    let deadline: ReturnType<typeof setTimeout> | undefined;
    const cleanup = () => {
      clearTimeout(deadline);
      conn.removeEventListener("icecandidate", check);
      conn.removeEventListener("icegatheringstatechange", check);
      signal.removeEventListener("abort", cancelled);
    };
    const cancelled = () => {
      if (settled) return;
      settled = true;
      cleanup();
      reject(new DOMException("Call preparation was cancelled", "AbortError"));
    };
    const check = () => {
      if (settled) return;
      if (signal.aborted) {
        cancelled();
        return;
      }
      const sdp = conn.localDescription?.sdp;
      if (
        conn.iceGatheringState !== "complete" &&
        !(
          allowRelaySnapshot &&
          sdp &&
          /^a=candidate:[^\r\n]+ typ relay(?: |\r?$)/m.test(sdp)
        )
      )
        return;
      settled = true;
      cleanup();
      if (!sdp || !/^a=candidate:\S+/m.test(sdp)) {
        reject(new Error("ICE gathering completed without a media candidate"));
        return;
      }
      resolve(sdp);
    };
    if (allowSiteRelay) {
      conn.addEventListener("icecandidate", check);
      deadline = setTimeout(() => {
        allowRelaySnapshot = true;
        check();
      }, 4000);
    }
    conn.addEventListener("icegatheringstatechange", check);
    signal.addEventListener("abort", cancelled, { once: true });
    check();
  });
}

export const useCalls = create<CallState>((set, get) => {
  let failedCameraSender: RTCRtpSender | null = null;
  let share: {
    sender: RTCRtpSender;
    camera: MediaStreamTrack;
    track: MediaStreamTrack;
    stream: MediaStream;
    ended: () => void;
  } | null = null;

  function releaseWindow() {
    const previous = share;
    share = null;
    if (previous) {
      previous.track.removeEventListener("ended", previous.ended);
      stopStream(previous.stream);
    }
    return previous;
  }

  function currentConnection(conn: RTCPeerConnection) {
    return pc === conn && get().phase === "connected";
  }
  function windowSender(conn: RTCPeerConnection) {
    return conn
      .getTransceivers()
      .find(
        ({ sender, currentDirection }) =>
          sender.track?.kind === "video" &&
          (currentDirection === "sendrecv" || currentDirection === "sendonly"),
      )?.sender;
  }

  function beginPreparation(): AbortSignal {
    callPreparation = new AbortController();
    return callPreparation.signal;
  }

  /** Build a peer connection wired to surface the remote stream + connection state. */
  function newPc(iceServers: RTCIceServer[], owner: string): RTCPeerConnection {
    const conn = new RTCPeerConnection({ iceServers });
    const callId = get().callId;
    conn.ontrack = (e) => {
      if (get().callId !== callId || pc !== conn) return;
      if (e.streams[0]) set({ remoteStream: e.streams[0] });
    };
    conn.onconnectionstatechange = () => {
      if (get().callId !== callId || pc !== conn) return;
      const s = conn.connectionState;
      if (s !== "connected") {
        stopQuality?.();
        stopQuality = undefined;
      }
      if (s === "connected") {
        if (typeof conn.getStats === "function")
          stopQuality ??= monitorCallQuality(conn, owner, undefined, 2000);
        history?.connected();
        if (connectTimer) clearTimeout(connectTimer);
        connectTimer = null;
        set({
          phase: "connected",
          reconnecting: false,
          windowShareAvailable:
            !lacksSystemWindowPicker() && !!windowSender(conn),
        });
      } else if (s === "disconnected" && get().phase === "connected") {
        set({ reconnecting: true, windowShareAvailable: false });
      } else if (s === "failed") {
        end("failed", "failed");
      }
    };
    return conn;
  }

  let stopBoardOwnerWatch: (() => void) | null = null;
  let offeredBoard: RTCDataChannel | null = null;
  function releaseOfferedBoard() {
    offeredBoard?.close();
    offeredBoard = null;
  }
  function forgetWhiteboard() {
    releaseOfferedBoard();
    boardPeer = null;
    stopBoardOwnerWatch?.();
    stopBoardOwnerWatch = null;
    callWhiteboard.close(false);
  }
  function beginWhiteboardOwner() {
    forgetWhiteboard();
    const { user, generation } = useAuth.getState();
    stopBoardOwnerWatch = useAuth.subscribe((now) => {
      if (now.user?.id !== user?.id || now.generation !== generation)
        forgetWhiteboard();
    });
  }

  function prepareWhiteboard(
    conn: RTCPeerConnection,
    caller: boolean,
    peer: { accountId: string | null },
    negotiate: boolean,
  ) {
    const ownerWatch = stopBoardOwnerWatch;
    if (!ownerWatch) return false;
    // Both endpoints create this ordered, fully reliable stream locally. Older
    // WebKit loses the distinction between unset and 65535 on received channels.
    let negotiated: RTCDataChannel | null = null;
    if (negotiate) {
      try {
        negotiated =
          conn.createDataChannel?.(WHITEBOARD_CHANNEL, {
            ordered: true,
            negotiated: true,
            id: BOARD_STREAM_ID,
          }) ?? null;
      } catch {
        // Use in-band negotiation with peers lacking externally negotiated streams.
      }
    }
    if (caller) {
      offeredBoard = negotiated;
      // Optional SCTP support must not prevent a legacy webview from placing a call.
      try {
        const channel = conn.createDataChannel?.(WHITEBOARD_CHANNEL, {
          ordered: true,
        });
        if (channel) callWhiteboard.attach(channel, "caller", peer.accountId);
      } catch {
        /* Voice/video can still negotiate normally. */
      }
    } else {
      let admitted =
        !!negotiated &&
        callWhiteboard.attach(negotiated, "callee", peer.accountId);
      const selected = admitted;
      conn.ondatachannel = ({ channel }) => {
        if (admitted || pc !== conn || stopBoardOwnerWatch !== ownerWatch) {
          channel.close();
          return;
        }
        admitted = callWhiteboard.attach(channel, "callee", peer.accountId);
      };
      return selected;
    }
    return !!offeredBoard;
  }

  // Reordered offers can arrive through a different route after cancellation.
  // Retain only recent authenticated device/call pairs, without an idle timer.
  const retired = new Map<string, number>();
  const acknowledged = new Set<string>();
  let ringingDeadlineStarted = false;
  function retire(device: string, id: string) {
    const key = JSON.stringify([device, id]);
    retired.delete(key);
    retired.set(key, performance.now() + 3 * CONNECT_TIMEOUT_MS);
    if (retired.size > 256) retired.delete(retired.keys().next().value!);
  }

  let pickupDecision: ((selected: boolean) => void) | null = null;
  let selectedDevice: string | null = null;
  let grantsSent = 0;

  function requestPickup(device: string, callId: string): Promise<boolean> {
    const session = useAuth.getState().generation;
    return new Promise((resolve) => {
      let timer: ReturnType<typeof setTimeout> | undefined;
      let attempts = 0;
      const finish = (selected: boolean) => {
        clearTimeout(timer);
        resolve(selected);
      };
      pickupDecision = finish;
      const request = async () => {
        if (
          pickupDecision !== finish ||
          useAuth.getState().generation !== session
        )
          return;
        attempts++;
        await send(device, { callId, kind: "ringing", pickup: "request" });
        if (pickupDecision === finish && attempts < MAX_PICKUP_ATTEMPTS) {
          timer = setTimeout(() => void request(), PICKUP_RETRY_MS);
        }
      };
      void request();
    });
  }
  let selectBeforeMedia = false;
  let offerRetryTimer: ReturnType<typeof setTimeout> | null = null;
  function stopOffering() {
    refreshRingingDevices = null;
    if (offerRetryTimer !== null) clearTimeout(offerRetryTimer);
    offerRetryTimer = null;
  }

  function selectDevice(device: string, callId: string) {
    stopOffering();
    selectedDevice = device;
    const others = ringingPeers.filter((id) => id !== device);
    ringingPeers = [device];
    armConnectTimeout(
      "waiting for the selected device’s answer",
      selectBeforeMedia ? PICKUP_TIMEOUT_MS : CONNECT_TIMEOUT_MS,
    );
    set({ peerId: device, phase: "connecting" });
    for (const other of others)
      void send(other, {
        callId,
        kind: "bye",
        reason: "hangup",
        answeredElsewhere: true,
      });
  }

  const priority = { hangup: 0, failed: 1, disabled: 2, busy: 3, decline: 4 };
  type BranchOutcome = ByeReason | "disabled";
  let branchOutcome: BranchOutcome | null = null;
  function finishBranch(device: string, reason: BranchOutcome) {
    if (!ringingPeers.includes(device)) return;
    ringingPeers = ringingPeers.filter((id) => id !== device);
    acknowledged.delete(device);
    // Prefer an explicit user decision over busy or unreachable siblings,
    // regardless of the order in which the transport reports their outcomes.
    if (!branchOutcome || priority[reason] > priority[branchOutcome])
      branchOutcome = reason;
    set({ remoteRinging: acknowledged.size > 0 });
    if (!ringingPeers.length)
      end(branchOutcome === "hangup" ? null : branchOutcome);
  }

  function cleanup() {
    stopQuality?.();
    stopQuality = undefined;
    stopOffering();
    pickupDecision?.(false);
    pickupDecision = null;
    selectedDevice = null;
    grantsSent = 0;
    selectBeforeMedia = false;
    branchOutcome = null;
    acknowledged.clear();
    ringingDeadlineStarted = false;
    releaseOfferedBoard();
    callWhiteboard.close(true);
    if (callWhiteboard.store.getState().phase !== "ended") {
      boardPeer = null;
      stopBoardOwnerWatch?.();
      stopBoardOwnerWatch = null;
    }
    failedCameraSender = null;
    releaseWindow();
    if (connectTimer) clearTimeout(connectTimer);
    connectTimer = null;
    callPreparation?.abort();
    callPreparation = null;
    if (pc) {
      pc.ondatachannel = null;
      pc.ontrack = null;
      pc.onconnectionstatechange = null;
      pc.close();
      pc = null;
    }
    pendingOffer = null;
    ringingPeers = [];
    outgoingOffered = false;
    const { localStream } = get();
    if (localStream) for (const t of localStream.getTracks()) t.stop();
  }

  /** Reset to idle, stopping media. `reason` is surfaced briefly to the UI. */
  let history: ReturnType<typeof acceptedCallHistory> = null;
  function end(
    reason: string | null,
    signalReason?: ByeReason,
    failureKind: CallFailureKind = "connection",
  ) {
    const { callId, peerId, phase } = get();
    if (peerId && callId) retire(peerId, callId);
    history?.end(
      reason === "failed" || signalReason === "failed",
      !reason && !signalReason,
    );
    history = null;
    if (signalReason && callId) {
      const targets = ringingPeers.length
        ? ringingPeers
        : peerId && (phase !== "outgoing" || outgoingOffered)
          ? [peerId]
          : [];
      for (const target of targets)
        void send(target, { callId, kind: "bye", reason: signalReason });
    }
    cleanup();
    set({
      phase: "idle",
      remoteRinging: false,
      peerId: null,
      peerAccountId: null,
      peerName: "",
      callId: null,
      video: reason === "failed" ? get().video : true,
      localStream: null,
      remoteStream: null,
      sharedWindow: null,
      reconnecting: false,
      windowShareAvailable: false,
      windowShareBusy: false,
      windowShareError: null,
      micOn: true,
      camOn: true,
      hasVideo: false,
      endedReason: reason,
      failureKind: reason === "failed" ? failureKind : null,
      retryTarget:
        reason === "failed" && failureKind !== "runtime"
          ? get().retryTarget
          : null,
    });
  }

  function canPrepareMedia() {
    if (typeof RTCPeerConnection === "function") return true;
    end("failed", "failed", "runtime");
    return false;
  }

  function armConnectTimeout(stage: string, timeout = CONNECT_TIMEOUT_MS) {
    if (connectTimer) clearTimeout(connectTimer);
    const callId = get().callId;
    connectTimer = setTimeout(() => {
      if (get().callId !== callId) return;
      if (["connecting", "outgoing", "incoming"].includes(get().phase)) {
        set({
          error: `Timed out during ${stage}.${pc ? ` ICE: ${pc.iceConnectionState}, gathering: ${pc.iceGatheringState}.` : ""}`,
        });
        end("failed", "failed", "timeout");
      }
    }, timeout);
  }

  return {
    phase: "idle",
    remoteRinging: false,
    peerId: null,
    peerAccountId: null,
    peerName: "",
    callId: null,
    video: true,
    localStream: null,
    remoteStream: null,
    sharedWindow: null,
    windowShareAvailable: false,
    windowShareBusy: false,
    windowShareError: null,
    micOn: true,
    reconnecting: false,
    camOn: true,
    hasVideo: false,
    endedReason: null,
    error: null,
    failureKind: null,
    retryTarget: null,

    startCall: async (target, video, currentDeviceIds) => {
      if (get().phase !== "idle" || useGroupVoice.getState().active) return;
      const initialDevices = initialRingingDevices(target.deviceIds);
      if (initialDevices.length === 0) return;
      const owner = useAuth.getState().user?.id;
      if (!owner) return;
      beginWhiteboardOwner();
      const ownerGeneration = useAuth.getState().generation;
      const callId = crypto.randomUUID();
      ringingPeers = [];
      set({
        phase: "outgoing",
        // Use a representative device until the recipient answers on one device.
        peerId: initialDevices[0],
        peerAccountId: target.accountId,
        peerName: target.name,
        callId,
        video,
        endedReason: null,
        error: null,
        failureKind: null,
        retryTarget: {
          target: { ...target, deviceIds: initialDevices },
          video,
          owner,
          generation: useAuth.getState().generation,
        },
      });
      if (!canPrepareMedia()) return;
      let captured = false;
      const signal = beginPreparation();
      try {
        const { stream, hasVideo } = await getLocalMedia(video, signal);
        captured = true;
        // The user may have hung up / logged out while the camera was opening. If so the
        // call was already torn down; release the capture we just acquired and bail, or it
        // leaks (camera light stays on) and we'd dial peers we abandoned.
        if (signal.aborted || useAuth.getState().user?.id !== owner) {
          stopStream(stream);
          if (!signal.aborted) end("failed", "failed");
          return;
        }
        if (!get().micOn)
          for (const track of stream.getAudioTracks()) track.enabled = false;
        set({ localStream: stream, hasVideo, camOn: hasVideo });
        // Preparation has the same bounded owner as ringing. Its retirement
        // aborts an unfinished native ICE wait and releases captured media.
        armConnectTimeout("site media configuration");
        // Use a local handle for negotiation so a concurrent cleanup() (which nulls the
        // module `pc`) can't turn these awaits into a null deref.
        const iceServers = await calls.iceServers(owner);
        if (signal.aborted || get().localStream !== stream) return;
        armConnectTimeout("offer preparation");
        const conn = newPc(iceServers, owner);
        pc = conn;
        for (const t of stream.getTracks()) conn.addTrack(t, stream);
        // Keep the remote camera negotiable when local capture falls back to audio.
        if (video && !hasVideo)
          conn.addTransceiver("video", { direction: "recvonly" });
        const negotiatedBoard = prepareWhiteboard(conn, true, target, true);
        const offer = await conn.createOffer();
        await conn.setLocalDescription(offer);
        const sdp = await gatherComplete(
          conn,
          signal,
          hasSiteRelay(iceServers),
        );
        if (signal.aborted || get().callId !== callId) return;
        if (useAuth.getState().user?.id !== owner) {
          end("failed", "failed");
          return;
        }
        // Only an explicit outgoing call grants permission. Answer/ICE/bye and
        // background signals never reach this path. Persist before any offer.
        armConnectTimeout("contact authorization");
        await privacy.initiateCallContact(owner, target.accountId);
        if (signal.aborted || get().callId !== callId) return;
        if (useAuth.getState().user?.id !== owner) {
          end("failed", "failed");
          return;
        }
        const myName = useAuth.getState().user?.display_name ?? "";
        // Camera permission and ICE gathering may outlive the click-time roster.
        ringingPeers = currentDeviceIds
          ? initialRingingDevices(currentDeviceIds(target.accountId))
          : [...initialDevices];
        if (!ringingPeers.length) {
          end("failed");
          return;
        }
        set({ peerId: ringingPeers[0] });
        // A second device can become reachable after the first offer.
        selectBeforeMedia = !!currentDeviceIds || ringingPeers.length > 1;
        const payload = JSON.stringify({
          callId,
          kind: "offer",
          acknowledgeRing: true,
          ...(selectBeforeMedia && { selectBeforeMedia: true }),
          sdp,
          whiteboardStream: negotiatedBoard ? BOARD_STREAM_ID : undefined,
          name: myName,
          video,
        });
        // The ringing deadline covers the first delivery and any directory renewal.
        outgoingOffered = true;
        armConnectTimeout(
          "offer delivery",
          currentDeviceIds ? OFFER_DELIVERY_TIMEOUT_MS : CONNECT_TIMEOUT_MS,
        );
        const offered = new Set(ringingPeers);
        const publishing = new Set<string>();
        const stillRinging = () =>
          !signal.aborted &&
          useAuth.getState().generation === ownerGeneration &&
          useAuth.getState().user?.id === owner &&
          get().callId === callId &&
          get().phase === "outgoing";
        const publish = async (device: string, mayRetry: boolean) => {
          publishing.add(device);
          try {
            await calls.signal(device, payload);
          } catch (error) {
            const transient =
              errorKind(error) === "relay-unreachable" ||
              errorKind(error) === "peer-unknown";
            if (
              stillRinging() &&
              !acknowledged.has(device) &&
              !(mayRetry && transient)
            )
              finishBranch(device, "failed");
          } finally {
            publishing.delete(device);
          }
        };
        if (currentDeviceIds) {
          refreshRingingDevices = () => {
            if (!stillRinging()) return;
            for (const device of currentDeviceIds(target.accountId)) {
              if (offered.size >= MAX_RINGING_DEVICES) break;
              if (offered.has(device)) continue;
              offered.add(device);
              ringingPeers.push(device);
              void publish(device, false);
            }
          };
        }
        await Promise.all(
          ringingPeers.map((device) => publish(device, !!currentDeviceIds)),
        );
        if (currentDeviceIds && stillRinging()) {
          offerRetryTimer = setTimeout(() => {
            offerRetryTimer = null;
            if (!stillRinging()) return;
            const eligible = new Set(currentDeviceIds(target.accountId));
            for (const device of [...ringingPeers]) {
              if (acknowledged.has(device) || publishing.has(device)) continue;
              if (eligible.has(device)) void publish(device, false);
              else finishBranch(device, "failed");
            }
          }, OFFER_RETRY_MS);
        }
      } catch (e) {
        // A cancelled operation can fail after another call owns the shared
        // media/connection. Never tear down that newer call with a stale error.
        if (signal.aborted) return;
        if (useAuth.getState().user?.id !== owner) {
          end("failed", "failed");
          return;
        }
        set({ error: errorMessage(e) });
        end("failed", "failed", captured ? "connection" : "capture");
      }
    },

    accept: async () => {
      const { phase, peerId, callId } = get();
      const owner = useAuth.getState().user?.id;
      if (!owner || phase !== "incoming" || !pendingOffer || !peerId || !callId)
        return;
      beginWhiteboardOwner();
      const offer = pendingOffer;
      armConnectTimeout(
        offer.selectBeforeMedia ? "pickup confirmation" : "answer preparation",
        offer.selectBeforeMedia ? PICKUP_TIMEOUT_MS : CONNECT_TIMEOUT_MS,
      );
      boardPeer = offer.peer;
      history = acceptedCallHistory(callId, offer.peer, false, offer.video);
      pendingOffer = null;
      if (!canPrepareMedia()) return;
      const signal = beginPreparation();
      set({ phase: "connecting" });
      if (offer.selectBeforeMedia) {
        if (!(await requestPickup(peerId, callId)) || signal.aborted) return;
        armConnectTimeout("answer preparation");
      }
      let captured = false;
      try {
        // Mirror the caller's media kind so the answer's m-lines match the offer
        // (non-trickle, single-shot — a mismatched track would need renegotiation).
        const { stream, hasVideo } = await getLocalMedia(offer.video, signal);
        captured = true;
        // The caller may have hung up (a `bye` resets us to idle) while the camera was
        // opening. If so, release the capture and bail rather than answering a dead call.
        if (signal.aborted) {
          stopStream(stream);
          return;
        }
        if (!get().micOn)
          for (const track of stream.getAudioTracks()) track.enabled = false;
        set({
          localStream: stream,
          hasVideo,
          camOn: hasVideo,
          phase: "connecting",
        });
        armConnectTimeout("site media configuration");
        const iceServers = await calls.iceServers(owner);
        if (signal.aborted || get().localStream !== stream) return;
        armConnectTimeout("answer preparation");
        const conn = newPc(iceServers, owner);
        pc = conn;
        for (const t of stream.getTracks()) conn.addTrack(t, stream);
        const negotiatedBoard = prepareWhiteboard(
          conn,
          false,
          offer.peer,
          offer.negotiatedBoard,
        );
        await conn.setRemoteDescription({ type: "offer", sdp: offer.sdp });
        const answer = await conn.createAnswer();
        await conn.setLocalDescription(answer);
        const sdp = await gatherComplete(
          conn,
          signal,
          hasSiteRelay(iceServers),
        );
        if (signal.aborted || get().callId !== callId) return;
        armConnectTimeout("answer delivery", ANSWER_PUBLICATION_TIMEOUT_MS);
        const payload = JSON.stringify({
          callId,
          kind: "answer",
          whiteboardStream: negotiatedBoard ? BOARD_STREAM_ID : undefined,
          sdp,
        });
        try {
          await calls.signal(peerId, payload);
        } catch (error) {
          if (signal.aborted || get().phase === "connected") return;
          if (errorKind(error) !== "relay-unreachable") throw error;
          // Allow one directory renewal before resubmitting the same answer.
          // The call's existing deadline and teardown both abort this wait.
          await new Promise<void>((resolve) => {
            const finish = () => {
              clearTimeout(timer);
              signal.removeEventListener("abort", finish);
              resolve();
            };
            const timer = setTimeout(finish, 5_000);
            signal.addEventListener("abort", finish, { once: true });
          });
          if (signal.aborted || get().phase !== "connecting") return;
          await calls.signal(peerId, payload);
        }
        if (signal.aborted || get().phase !== "connecting") return;
        armConnectTimeout("media connection");
      } catch (e) {
        if (signal.aborted) return;
        set({ error: errorMessage(e) });
        end("failed", "failed", captured ? "connection" : "capture");
      }
    },

    decline: () => {
      if (get().phase !== "incoming") return;
      end(null, "decline");
    },

    hangup: () => {
      if (get().phase === "idle") return;
      end(null, "hangup");
    },

    toggleMic: () => {
      const { localStream, micOn } = get();
      if (
        !localStream &&
        get().phase !== "connecting" &&
        get().phase !== "outgoing"
      )
        return;
      const next = !micOn;
      for (const t of localStream?.getAudioTracks() ?? []) t.enabled = next;
      set({ micOn: next });
    },

    startWindowShare: async () => {
      const conn = pc;
      const media = navigator.mediaDevices;
      const { hasVideo, windowShareBusy } = get();
      if (
        !conn ||
        !currentConnection(conn) ||
        get().reconnecting ||
        !hasVideo ||
        windowShareBusy ||
        share ||
        !media?.getDisplayMedia ||
        lacksSystemWindowPicker()
      )
        return;
      const sender = windowSender(conn);
      const camera = get().localStream?.getVideoTracks()[0];
      if (!sender || !camera) return;

      set({ windowShareBusy: true, windowShareError: null });
      try {
        const stream = await media.getDisplayMedia({
          video: { displaySurface: "window", frameRate: { max: 15 } },
          audio: false,
        });
        if (!currentConnection(conn) || get().reconnecting) {
          stopStream(stream);
          if (currentConnection(conn))
            set({ windowShareError: "shareNotStarted" });
          return;
        }
        const track = stream.getVideoTracks()[0];
        if (
          track?.getSettings().displaySurface !== "window" ||
          stream.getTracks().length !== 1
        ) {
          stopStream(stream);
          set({ windowShareError: "windowRequired" });
          return;
        }
        if ("contentHint" in track) track.contentHint = "detail";
        share = {
          sender,
          camera,
          track,
          stream,
          ended: () => {
            void get().stopWindowShare();
          },
        };
        await sender.replaceTrack(track);
        if (!currentConnection(conn)) return;
        if (track.readyState === "ended") {
          await get().stopWindowShare();
          return;
        }
        track.addEventListener("ended", share.ended, { once: true });
        set({ sharedWindow: stream });
      } catch (error) {
        if (!currentConnection(conn)) return;
        const pickerDismissed =
          !share &&
          error instanceof DOMException &&
          (error.name === "NotAllowedError" || error.name === "AbortError");
        releaseWindow();
        set({
          windowShareError: pickerDismissed ? "shareNotStarted" : "shareFailed",
        });
      } finally {
        if (currentConnection(conn)) set({ windowShareBusy: false });
      }
    },

    stopWindowShare: async () => {
      const conn = pc;
      if (!conn || !currentConnection(conn)) return;
      const previous = releaseWindow();
      if (!previous) return;
      set({
        sharedWindow: null,
        windowShareBusy: true,
        windowShareError: null,
      });
      try {
        await previous.sender.replaceTrack(previous.camera);
        if (currentConnection(conn)) failedCameraSender = null;
      } catch {
        if (currentConnection(conn)) {
          previous.camera.enabled = false;
          failedCameraSender = previous.sender;
          set({ windowShareError: "restoreFailed", camOn: false });
        }
      } finally {
        if (currentConnection(conn)) set({ windowShareBusy: false });
      }
    },

    toggleCam: () => {
      const { localStream, camOn, hasVideo } = get();
      if (!localStream || !hasVideo) return;
      const next = !camOn;
      if (failedCameraSender) {
        const sender = failedCameraSender;
        const camera = localStream.getVideoTracks()[0];
        const conn = pc;
        if (
          !conn ||
          !currentConnection(conn) ||
          !camera ||
          get().reconnecting ||
          get().windowShareBusy ||
          share
        )
          return;
        set({ windowShareBusy: true });
        void sender
          .replaceTrack(camera)
          .then(() => {
            if (!currentConnection(conn) || sender !== failedCameraSender)
              return;
            failedCameraSender = null;
            camera.enabled = true;
            set({ camOn: true, windowShareError: null });
          })
          .catch(() => {
            if (currentConnection(conn))
              set({ windowShareError: "restoreFailed" });
          })
          .finally(() => {
            if (currentConnection(conn)) set({ windowShareBusy: false });
          });
        return;
      }
      for (const t of localStream.getVideoTracks()) t.enabled = next;
      set({ camOn: next });
    },

    onSignal: (e, peerAccountId = null) => {
      const msg = parseSignal(e.payload);
      if (!msg) return;
      const { phase, callId, peerId } = get();

      if (msg.kind === "bye") retire(e.from, msg.callId);
      if (msg.kind === "offer") {
        if (
          (retired.get(JSON.stringify([e.from, msg.callId])) ?? 0) >
          performance.now()
        )
          return;
        if (msg.callId === callId && peerId === e.from) return;
        // Older callers recognize "failed" and stop ringing immediately.
        if (!useSettings.getState().callsEnabled) {
          void send(e.from, {
            callId: msg.callId,
            kind: "bye",
            reason: "failed",
            callsDisabled: true,
          });
          return;
        }
        // Busy: already in a call → tell the caller, don't disturb the active one.
        if (phase !== "idle" || useGroupVoice.getState().active) {
          void send(e.from, {
            callId: msg.callId,
            kind: "bye",
            reason: "busy",
          });
          return;
        }
        pendingOffer = {
          sdp: msg.sdp,
          video: msg.video,
          selectBeforeMedia: msg.selectBeforeMedia === true,
          negotiatedBoard: msg.whiteboardStream === BOARD_STREAM_ID,
          peer: { deviceId: e.from, accountId: peerAccountId },
        };
        set({
          phase: "incoming",
          peerId: e.from,
          peerAccountId,
          peerName: msg.name || "",
          callId: msg.callId,
          video: msg.video,
          endedReason: null,
          error: null,
          failureKind: null,
          retryTarget: null,
        });
        if (msg.acknowledgeRing === true) {
          void send(e.from, { callId: msg.callId, kind: "ringing" });
        }
        armConnectTimeout("incoming ringing");
        return;
      }

      // answer / bye only apply to OUR current call id.
      if (msg.callId !== callId) return;

      if (msg.kind === "ringing") {
        if (msg.pickup === "grant") {
          if (phase === "connecting" && peerId === e.from) {
            pickupDecision?.(true);
            pickupDecision = null;
          }
          return;
        }
        if (msg.pickup === "request") {
          if (!selectBeforeMedia || !ringingPeers.includes(e.from)) return;
          if (phase === "outgoing") selectDevice(e.from, callId);
          if (selectedDevice === e.from && grantsSent < MAX_PICKUP_ATTEMPTS) {
            grantsSent++;
            void send(e.from, { callId, kind: "ringing", pickup: "grant" });
          }
          return;
        }
        if (phase === "outgoing" && ringingPeers.includes(e.from)) {
          if (!ringingDeadlineStarted) {
            ringingDeadlineStarted = true;
            armConnectTimeout("outgoing ringing");
          }
          acknowledged.add(e.from);
          set({ remoteRinging: true });
        }
        return;
      }
      if (msg.kind === "answer") {
        if (
          !pc ||
          (phase !== "outgoing" &&
            !(phase === "connecting" && selectedDevice === e.from))
        )
          return;
        // First device to answer wins. Accept an answer only from a device we're ringing
        // (authenticated `from`), lock the call to it, and cancel the other devices so they
        // stop ringing. The SDP's DTLS fingerprint is trustworthy because `from` is the
        // backend-authenticated peer, so applying it pins the media leg to the real device.
        if (!ringingPeers.includes(e.from)) return;
        if (!selectedDevice) selectDevice(e.from, callId);
        if (offeredBoard && msg.whiteboardStream === BOARD_STREAM_ID) {
          const channel = offeredBoard;
          offeredBoard = null;
          const accountId =
            get().retryTarget?.target.accountId ??
            callWhiteboard.store.getState().peerAccountId;
          callWhiteboard.close(false);
          callWhiteboard.attach(channel, "caller", accountId);
        } else {
          releaseOfferedBoard();
        }
        const target = get().retryTarget?.target;
        if (target)
          history = acceptedCallHistory(msg.callId, target, true, get().video);
        ringingPeers = [];
        armConnectTimeout("media connection");
        const conn = pc;
        void conn
          .setRemoteDescription({ type: "answer", sdp: msg.sdp })
          .catch(() => {
            if (pc === conn) end("failed", "failed");
          });
        return;
      }

      if (msg.kind === "bye") {
        // Surface only a peer-driven reason (declined / busy); hangup/failed end quietly.
        const note =
          msg.reason === "decline" || msg.reason === "busy" ? msg.reason : null;
        // A still-ringing device declined / was busy / unreachable: drop just that device,
        // and only end the call once NONE remain (the others may still pick up).
        if (phase === "outgoing") {
          finishBranch(
            e.from,
            msg.reason === "failed" && msg.callsDisabled === true
              ? "disabled"
              : msg.reason,
          );
          return;
        }
        // Otherwise it's the connected / locked peer (or the caller, for an incoming call)
        // hanging up — end the call.
        if (e.from === peerId) {
          const siblingPickedUp =
            msg.reason === "hangup" &&
            msg.answeredElsewhere === true &&
            !outgoingOffered &&
            (phase === "incoming" || phase === "connecting");
          end(
            siblingPickedUp
              ? "answeredElsewhere"
              : msg.reason === "failed"
                ? "failed"
                : note,
          );
        }
      }
    },

    clearEnded: () =>
      set({
        endedReason: null,
        error: null,
        failureKind: null,
        retryTarget: null,
      }),

    teardown: () => {
      end(null, "hangup");
      retired.clear();
      forgetWhiteboard();
    },
  };
});
