import { acceptedCallHistory } from "./directCallHistory";
import { lacksSystemWindowPicker } from "@/lib/platform";
import { callWhiteboard, WHITEBOARD_CHANNEL } from "./callWhiteboard";
import { useGroupVoice } from "./groupVoice";
import { create } from "zustand";
import { calls, privacy } from "@/lib/api";
import { errorMessage } from "@/lib/error";
import { useAuth } from "@/store/auth";
import { useSettings } from "@/store/settings";
import { rosterProjection } from "@/lib/rosterProjection";
import type { CallSignalEvent, PeerInfo } from "@/lib/types";

/**
 * 1:1 voice/video calling over WebRTC, signaled across the mesh (see lib/api `calls`).
 *
 * Topology: LAN, peers know each other's IPs, so the RTCPeerConnection uses ONLY host
 * candidates (`iceServers: []`) — no STUN/TURN. ICE is NON-trickle: we wait for native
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
      whiteboardStream?: number;
    }
  | { callId: string; kind: "answer"; sdp: string; whiteboardStream?: number }
  | { callId: string; kind: "bye"; reason: ByeReason };

function parseSignal(payload: string): Signal | null {
  let value: unknown;
  try {
    value = JSON.parse(payload);
  } catch {
    return null;
  }
  if (!value || typeof value !== "object" || Array.isArray(value)) return null;
  const msg = value as Record<string, unknown>;
  if ("protocol" in msg || typeof msg.callId !== "string" || !msg.callId)
    return null;
  if (msg.kind === "offer") {
    return typeof msg.sdp === "string" &&
      typeof msg.name === "string" &&
      typeof msg.video === "boolean"
      ? (msg as unknown as Signal)
      : null;
  }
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
  /** Every discovered device of that account. We ring them ALL; the first to answer wins
   * and the rest are cancelled — a contact signed in on several devices rings everywhere. */
  deviceIds: string[];
}

export type CallFailureKind = "capture" | "connection" | "timeout";

interface CallState {
  phase: CallPhase;
  peerId: string | null;
  peerName: string;
  callId: string | null;
  /** Whether this call was placed as a VIDEO call (vs a voice-only call). */
  video: boolean;
  localStream: MediaStream | null;
  remoteStream: MediaStream | null;
  sharedWindow: MediaStream | null;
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

  startCall: (target: CallTarget, video: boolean) => Promise<void>;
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
let pcPreparation: AbortController | null = null;
// Each incoming offer owns a distinct binding. Accept transfers that same object
// to the connection and retained snapshot, so a later ringing offer cannot rebind it.
type IncomingPeer = { deviceId: string; accountId: string | null };
let boardPeer: IncomingPeer | null = null;
let pendingOffer: {
  sdp: string;
  video: boolean;
  peer: IncomingPeer;
  negotiatedBoard: boolean;
} | null = null;
let connectTimer: ReturnType<typeof setTimeout> | null = null;
/** While an OUTGOING call is ringing, the devices still being rung (we offered to all of the
 * account's devices). Emptied once one answers (it becomes the locked `peerId`) or the call
 * ends. Always empty for an incoming call. */
let ringingPeers: string[] = [];
let outgoingOffered = false;

/** Called only when the chat runtime publishes a changed, owner-checked roster. */
export function observeCallPeerRoster(peers: readonly PeerInfo[]) {
  for (const peer of [pendingOffer?.peer, boardPeer]) {
    if (!peer || peer.accountId) continue;
    const account = rosterProjection(peers).accountForDevice(peer.deviceId);
    if (!account) continue;
    peer.accountId = account;
    if (peer === boardPeer) callWhiteboard.bindPeerAccount(account);
  }
}

const CONNECT_TIMEOUT_MS = 20_000;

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
): Promise<{ stream: MediaStream; hasVideo: boolean }> {
  try {
    const stream = await navigator.mediaDevices.getUserMedia({
      audio: true,
      video,
    });
    return { stream, hasVideo: stream.getVideoTracks().length > 0 };
  } catch {
    // Fall back to audio-only (no camera, or a webview that can't open video).
    const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
    return { stream, hasVideo: false };
  }
}

/** Non-trickle signaling requires a complete, usable description. Call retirement
 * cancels this wait; elapsed time alone never certifies candidate readiness. */
export function gatherComplete(
  conn: RTCPeerConnection,
  signal: AbortSignal,
): Promise<string> {
  return new Promise((resolve, reject) => {
    let settled = false;
    const cleanup = () => {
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
      if (conn.iceGatheringState !== "complete") return;
      settled = true;
      cleanup();
      const sdp = conn.localDescription?.sdp;
      if (!sdp || !/^a=candidate:\S+/m.test(sdp)) {
        reject(new Error("ICE gathering completed without a media candidate"));
        return;
      }
      resolve(sdp);
    };
    conn.addEventListener("icegatheringstatechange", check);
    signal.addEventListener("abort", cancelled, { once: true });
    check();
  });
}

export const useCalls = create<CallState>((set, get) => {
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

  /** Build a peer connection wired to surface the remote stream + connection state. */
  function newPc(): { conn: RTCPeerConnection; signal: AbortSignal } {
    const conn = new RTCPeerConnection({ iceServers: [] });
    const preparation = new AbortController();
    pcPreparation = preparation;
    const callId = get().callId;
    conn.ontrack = (e) => {
      if (get().callId !== callId || pc !== conn) return;
      if (e.streams[0]) set({ remoteStream: e.streams[0] });
    };
    conn.onconnectionstatechange = () => {
      if (get().callId !== callId || pc !== conn) return;
      const s = conn.connectionState;
      if (s === "connected") {
        history?.connected();
        if (connectTimer) clearTimeout(connectTimer);
        connectTimer = null;
        set({
          phase: "connected",
          windowShareAvailable:
            !lacksSystemWindowPicker() && !!windowSender(conn),
        });
      } else if (s === "failed") {
        end("failed", "failed");
      }
    };
    return { conn, signal: preparation.signal };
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

  function cleanup() {
    releaseOfferedBoard();
    callWhiteboard.close(true);
    if (callWhiteboard.store.getState().phase !== "ended") {
      boardPeer = null;
      stopBoardOwnerWatch?.();
      stopBoardOwnerWatch = null;
    }
    releaseWindow();
    if (connectTimer) clearTimeout(connectTimer);
    connectTimer = null;
    pcPreparation?.abort();
    pcPreparation = null;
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
      peerId: null,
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
      camOn: true,
      hasVideo: false,
      endedReason: reason,
      failureKind: reason === "failed" ? failureKind : null,
      retryTarget: reason === "failed" ? get().retryTarget : null,
    });
  }

  function armConnectTimeout() {
    if (connectTimer) clearTimeout(connectTimer);
    const callId = get().callId;
    connectTimer = setTimeout(() => {
      if (get().callId !== callId) return;
      if (["connecting", "outgoing", "incoming"].includes(get().phase)) {
        end("failed", "failed", "timeout");
      }
    }, CONNECT_TIMEOUT_MS);
  }

  return {
    phase: "idle",
    peerId: null,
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
    camOn: true,
    hasVideo: false,
    endedReason: null,
    error: null,
    failureKind: null,
    retryTarget: null,

    startCall: async (target, video) => {
      if (get().phase !== "idle" || useGroupVoice.getState().active) return;
      if (target.deviceIds.length === 0) return;
      const owner = useAuth.getState().user?.id;
      if (!owner) return;
      beginWhiteboardOwner();
      const callId = crypto.randomUUID();
      ringingPeers = [];
      set({
        phase: "outgoing",
        // A representative device for the glyph/roster lookup until one answers and locks in.
        peerId: target.deviceIds[0],
        peerName: target.name,
        callId,
        video,
        endedReason: null,
        error: null,
        failureKind: null,
        retryTarget: {
          target: { ...target, deviceIds: [...target.deviceIds] },
          video,
          owner,
          generation: useAuth.getState().generation,
        },
      });
      let captured = false;
      let preparation: AbortSignal | null = null;
      try {
        const { stream, hasVideo } = await getLocalMedia(video);
        captured = true;
        // The user may have hung up / logged out while the camera was opening. If so the
        // call was already torn down; release the capture we just acquired and bail, or it
        // leaks (camera light stays on) and we'd dial peers we abandoned.
        if (get().callId !== callId || useAuth.getState().user?.id !== owner) {
          stopStream(stream);
          if (get().callId === callId) end("failed", "failed");
          return;
        }
        set({ localStream: stream, hasVideo, camOn: hasVideo });
        // Preparation has the same bounded owner as ringing. Its retirement
        // aborts an unfinished native ICE wait and releases captured media.
        armConnectTimeout();
        // Use a local handle for negotiation so a concurrent cleanup() (which nulls the
        // module `pc`) can't turn these awaits into a null deref.
        const { conn, signal } = newPc();
        preparation = signal;
        pc = conn;
        for (const t of stream.getTracks()) conn.addTrack(t, stream);
        const negotiatedBoard = prepareWhiteboard(conn, true, target, true);
        const offer = await conn.createOffer();
        await conn.setLocalDescription(offer);
        const sdp = await gatherComplete(conn, signal);
        if (signal.aborted || get().callId !== callId) return;
        if (useAuth.getState().user?.id !== owner) {
          end("failed", "failed");
          return;
        }
        // Only an explicit outgoing call grants permission. Answer/ICE/bye and
        // background signals never reach this path. Persist before any offer.
        await privacy.initiateContact(owner, target.accountId);
        if (signal.aborted || get().callId !== callId) return;
        if (useAuth.getState().user?.id !== owner) {
          end("failed", "failed");
          return;
        }
        const myName = useAuth.getState().user?.display_name ?? "";
        const payload = JSON.stringify({
          callId,
          kind: "offer",
          sdp,
          whiteboardStream: negotiatedBoard ? BOARD_STREAM_ID : undefined,
          name: myName,
          video,
        });
        // Ring every device of the account. NOT best-effort: if EVERY device is unreachable
        // the node errors on all of them, and we surface that at once rather than waiting out
        // the 20s timeout. As long as one offer is delivered, the call proceeds.
        ringingPeers = [...target.deviceIds];
        outgoingOffered = true;
        armConnectTimeout();
        const results = await Promise.allSettled(
          target.deviceIds.map((d) => calls.signal(d, payload)),
        );
        if (signal.aborted || get().callId !== callId) return;
        if (results.every((r) => r.status === "rejected")) {
          end("failed", "failed");
          return;
        }
      } catch (e) {
        // A cancelled operation can fail after another call owns the shared
        // media/connection. Never tear down that newer call with a stale error.
        if (preparation?.aborted || get().callId !== callId) return;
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
      if (phase !== "incoming" || !pendingOffer || !peerId || !callId) return;
      beginWhiteboardOwner();
      const offer = pendingOffer;
      boardPeer = offer.peer;
      history = acceptedCallHistory(callId, offer.peer, false, offer.video);
      pendingOffer = null;
      let captured = false;
      let preparation: AbortSignal | null = null;
      try {
        // Mirror the caller's media kind so the answer's m-lines match the offer
        // (non-trickle, single-shot — a mismatched track would need renegotiation).
        const { stream, hasVideo } = await getLocalMedia(offer.video);
        captured = true;
        // The caller may have hung up (a `bye` resets us to idle) while the camera was
        // opening. If so, release the capture and bail rather than answering a dead call.
        if (get().callId !== callId) {
          stopStream(stream);
          return;
        }
        set({
          localStream: stream,
          hasVideo,
          camOn: hasVideo,
          phase: "connecting",
        });
        const { conn, signal } = newPc();
        preparation = signal;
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
        const sdp = await gatherComplete(conn, signal);
        if (signal.aborted || get().callId !== callId) return;
        await calls.signal(
          peerId,
          JSON.stringify({
            callId,
            kind: "answer",
            whiteboardStream: negotiatedBoard ? BOARD_STREAM_ID : undefined,
            sdp,
          }),
        );
        if (signal.aborted || get().callId !== callId) return;
        armConnectTimeout();
      } catch (e) {
        if (preparation?.aborted || get().callId !== callId) return;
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
      if (!localStream) return;
      const next = !micOn;
      for (const t of localStream.getAudioTracks()) t.enabled = next;
      set({ micOn: next });
    },

    startWindowShare: async () => {
      const conn = pc;
      const media = navigator.mediaDevices;
      const { hasVideo, windowShareBusy } = get();
      if (
        !conn ||
        !currentConnection(conn) ||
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
        if (!currentConnection(conn)) {
          stopStream(stream);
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
      } catch {
        if (currentConnection(conn)) set({ windowShareError: "restoreFailed" });
      } finally {
        if (currentConnection(conn)) set({ windowShareBusy: false });
      }
    },

    toggleCam: () => {
      const { localStream, camOn, hasVideo } = get();
      if (!localStream || !hasVideo) return;
      const next = !camOn;
      for (const t of localStream.getVideoTracks()) t.enabled = next;
      set({ camOn: next });
    },

    onSignal: (e, peerAccountId = null) => {
      const msg = parseSignal(e.payload);
      if (!msg) return;
      const { phase, callId, peerId } = get();

      if (msg.kind === "offer") {
        // Opt-out: if the experimental calls feature is disabled, don't ring at all —
        // decline so the caller gets immediate feedback instead of a 20s timeout.
        if (!useSettings.getState().callsEnabled) {
          void send(e.from, {
            callId: msg.callId,
            kind: "bye",
            reason: "decline",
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
          negotiatedBoard: msg.whiteboardStream === BOARD_STREAM_ID,
          peer: { deviceId: e.from, accountId: peerAccountId },
        };
        set({
          phase: "incoming",
          peerId: e.from,
          peerName: msg.name || "",
          callId: msg.callId,
          video: msg.video,
          endedReason: null,
          error: null,
          failureKind: null,
          retryTarget: null,
        });
        armConnectTimeout();
        return;
      }

      // answer / bye only apply to OUR current call id.
      if (msg.callId !== callId) return;

      if (msg.kind === "answer") {
        if (phase !== "outgoing" || !pc) return;
        // First device to answer wins. Accept an answer only from a device we're ringing
        // (authenticated `from`), lock the call to it, and cancel the other devices so they
        // stop ringing. The SDP's DTLS fingerprint is trustworthy because `from` is the
        // backend-authenticated peer, so applying it pins the media leg to the real device.
        if (!ringingPeers.includes(e.from)) return;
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
        const losers = ringingPeers.filter((d) => d !== e.from);
        ringingPeers = [];
        set({ peerId: e.from, phase: "connecting" }); // lock before asynchronous SDP work
        for (const d of losers)
          void send(d, { callId, kind: "bye", reason: "hangup" });
        void pc
          .setRemoteDescription({ type: "answer", sdp: msg.sdp })
          .catch(() => {
            if (get().callId === callId) end("failed", "failed");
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
          if (!ringingPeers.includes(e.from)) return;
          ringingPeers = ringingPeers.filter((d) => d !== e.from);
          if (ringingPeers.length === 0) end(note);
          return;
        }
        // Otherwise it's the connected / locked peer (or the caller, for an incoming call)
        // hanging up — end the call.
        if (e.from === peerId) end(msg.reason === "failed" ? "failed" : note);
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
      forgetWhiteboard();
    },
  };
});
