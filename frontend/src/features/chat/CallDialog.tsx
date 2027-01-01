import * as CallModal from "@radix-ui/react-dialog";
import { preserveNewerFocusOnClose } from "@/components/ui/focus-restoration";
import { PermissionLink } from "./DevicePermissions";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import {
  Maximize2,
  Minimize2,
  PictureInPicture2,
  Mic,
  MicOff,
  MonitorUp,
  Phone,
  PhoneIncoming,
  PhoneOff,
  Video as VideoIcon,
  VideoOff,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { IdentityGlyph } from "@/components/identity";
import { usePresence } from "@/store/presence";
import { useCalls, type CallPhase } from "@/store/calls";
import { useChat } from "@/store/chat";
import { useSettings } from "@/store/settings";
import { isMacOverlay, lacksSystemWindowPicker } from "@/lib/platform";
import { shortId } from "@/lib/format";
import { playCallTone } from "@/lib/ringtones";
import { cn } from "@/lib/utils";
import { rosterProjection } from "@/lib/rosterProjection";
import { ease, useMotionOK } from "@/lib/motion";
import { useAuth } from "@/store/auth";
import { CallWhiteboard } from "./chatViews";
import { CallWhiteboardEntry } from "./CallWhiteboardEntry";
import { useCallWhiteboard } from "@/store/callWhiteboard";
import { CallConnectionNotice } from "./CallConnectionNotice";
import { clientCompatibilityIssue } from "@/lib/clientCompatibility";

/** An upgraded relay may offer live device signaling alongside mailbox delivery. */
function callDeviceIds(accountId: string) {
  return rosterProjection(useChat.getState().peers)
    .contactDevicesForAccount(accountId)
    .filter(
      (peer) =>
        peer.directly_reachable !== false || peer.relay_call_available === true,
    )
    .map((peer) => peer.user_id);
}

/** Offer voice and video calls when calling is enabled and a contact device is reachable. */
export function CallButtons({
  accountId,
  name,
}: {
  accountId: string;
  name: string;
}) {
  const { t } = useTranslation();
  const callsEnabled = useSettings((s) => s.callsEnabled);
  const phase = useCalls((s) => s.phase);
  const online = usePresence(
    (s) => callsEnabled && s.map[accountId]?.online === true,
  );
  const [choosing, choose] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const compactTrigger = useRef<HTMLButtonElement | null>(null);
  const lastTrigger = useRef<HTMLButtonElement | null>(null);
  // Subscribe to a BOOLEAN (does the account have any discovered device?), not the whole
  // roster array — the array's identity changes every ~4s on the roster poll and would
  // re-render the header for nothing.
  const hasDevice = useChat(
    (s) =>
      rosterProjection(s.peers).contactDevicesForAccount(accountId).length > 0,
  );
  if (!callsEnabled) return null;
  const canCall = phase === "idle" && online && hasDevice;
  const unavailableHint = !online
    ? t("call.offlineHint")
    : !hasDevice
      ? t("call.capabilityHint")
      : t("call.offlineHint");
  const start = (video: boolean, trigger: HTMLButtonElement) => {
    lastTrigger.current = trigger;
    // Read the device list fresh at click time. Ring EVERY discovered device of the account
    // (first-to-answer wins; see store/calls.ts).
    const deviceIds = callDeviceIds(accountId);
    if (!deviceIds.length) {
      setUnavailable(true);
      return;
    }
    void useCalls
      .getState()
      .startCall({ name, accountId, deviceIds }, video, callDeviceIds);
  };
  return (
    <>
      <Popover open={choosing} onOpenChange={choose}>
        <PopoverTrigger asChild>
          <Button
            ref={compactTrigger}
            className="@[500px]:hidden"
            variant="ghost"
            size="icon"
            disabled={!canCall}
            aria-label={t("call.voice") + " / " + t("call.video")}
            title={
              canCall
                ? t("call.voice") + " / " + t("call.video")
                : unavailableHint
            }
          >
            <Phone className="size-4" />
          </Button>
        </PopoverTrigger>
        <PopoverContent align="end" className="flex w-48 flex-col">
          {[false, true].map((video) => (
            <Button
              key={String(video)}
              className="justify-start"
              variant="ghost"
              disabled={!canCall}
              onClick={(e) => {
                choose(false);
                start(video, compactTrigger.current ?? e.currentTarget);
              }}
            >
              {video ? <VideoIcon /> : <Phone />}
              {t(video ? "call.video" : "call.voice")}
            </Button>
          ))}
        </PopoverContent>
      </Popover>
      <div className="hidden items-center gap-0.5 @[500px]:flex">
        <Button
          variant="ghost"
          size="icon"
          disabled={!canCall}
          data-testid="conversation-call-voice"
          aria-label={t("call.voice")}
          title={canCall ? t("call.voice") : unavailableHint}
          onClick={(event) => start(false, event.currentTarget)}
        >
          <Phone className="h-4 w-4" />
        </Button>
        <Button
          variant="ghost"
          size="icon"
          disabled={!canCall}
          data-testid="conversation-call-video"
          aria-label={t("call.video")}
          title={canCall ? t("call.video") : unavailableHint}
          onClick={(event) => start(true, event.currentTarget)}
        >
          <VideoIcon className="h-4 w-4" />
        </Button>
      </div>
      <CallConnectionNotice
        open={unavailable}
        onOpenChange={setUnavailable}
        unavailable
        returnFocus={() => lastTrigger.current?.focus()}
      />
    </>
  );
}

/** A `<video>` bound to a MediaStream via srcObject (which can't be set declaratively). */
function StreamVideo({
  boardVisible = false,
  stream,
  muted,
  className,
}: {
  stream: MediaStream | null;
  boardVisible?: boolean;
  muted?: boolean;
  className?: string;
}) {
  const { t } = useTranslation();
  const ref = useRef<HTMLVideoElement>(null);
  const [blocked, setBlocked] = useState<MediaStream | null>(null);
  const play = (player: HTMLVideoElement, source: MediaStream) => {
    void player.play().then(
      () => {
        if (player.srcObject === source) setBlocked(null);
      },
      () => {
        if (player.srcObject === source) setBlocked(source);
      },
    );
  };
  useEffect(() => {
    const player = ref.current;
    if (!player) return;
    player.srcObject = stream;
    // `autoPlay` alone isn't enough on autoplay-restricted webviews (WKWebView/WebKitGTK):
    // without an explicit play() the remote video/audio can stay paused though the stream
    // is flowing. A user gesture can recover autoplay denial.
    if (stream) play(player, stream);
    return () => {
      player.pause();
      player.srcObject = null;
    };
  }, [stream]);
  return (
    <>
      <video
        ref={ref}
        autoPlay
        playsInline
        muted={muted}
        className={className}
        onPlaying={() => setBlocked(null)}
      />
      {stream && blocked === stream && (
        <div
          role="alert"
          className={
            boardVisible
              ? "flex shrink-0 justify-center p-2"
              : muted
                ? "absolute inset-x-2 top-14 z-20 flex justify-center"
                : "absolute inset-x-2 bottom-2 z-20 flex justify-center"
          }
        >
          <Button
            variant="secondary"
            className="h-auto max-w-full whitespace-normal"
            onClick={() => {
              if (ref.current) play(ref.current, stream);
            }}
          >
            {t(muted ? "call.resumePreview" : "call.resumePlayback")}
          </Button>
        </div>
      )}
    </>
  );
}

/** Ring while a call is incoming/outgoing, using the user's chosen ringtone (see
 * lib/ringtones.ts). The caller always hears the standard ringback. */
function useCallTone(phase: CallPhase) {
  const ringtone = useSettings((s) => s.ringtone);
  useEffect(() => {
    if (phase !== "incoming" && phase !== "outgoing") return;
    return playCallTone(phase, ringtone);
  }, [phase, ringtone]);
}

const STATUS_KEY: Record<CallPhase, string> = {
  idle: "",
  outgoing: "call.calling",
  incoming: "call.incoming",
  connecting: "call.connecting",
  connected: "call.inCall",
  ended: "",
};

/** The call overlay: renders whenever a call is active (and a brief toast after one ends).
 * Mounted once at the app root. */
export function CallDialog() {
  const { t } = useTranslation();
  const motionOK = useMotionOK();
  const phase = useCalls((s) => s.phase);
  const remoteRinging = useCalls((s) => s.remoteRinging);
  const peerName = useCalls((s) => s.peerName);
  const peerId = useCalls((s) => s.peerId);
  const peerAccountId = useCalls((s) => s.peerAccountId);
  // Prefer the name from our own roster (keyed by the AUTHENTICATED device id) over the
  // caller's self-asserted offer name. Select the derived NAME (a stable string), not the
  // roster array, so the always-mounted overlay doesn't re-render on every ~4s roster poll.
  const rosterName = useChat((s) =>
    peerId ? rosterProjection(s.peers).nameForDevice(peerId) : null,
  );
  const localStream = useCalls((s) => s.localStream);
  const remoteStream = useCalls((s) => s.remoteStream);
  const micOn = useCalls((s) => s.micOn);
  const camOn = useCalls((s) => s.camOn);
  const hasVideo = useCalls((s) => s.hasVideo);
  const video = useCalls((s) => s.video);
  const endedReason = useCalls((s) => s.endedReason);
  const error = useCalls((s) => s.error);
  const accept = useCalls((s) => s.accept);
  const decline = useCalls((s) => s.decline);
  const hangup = useCalls((s) => s.hangup);
  const toggleMic = useCalls((s) => s.toggleMic);
  const toggleCam = useCalls((s) => s.toggleCam);
  const sharedWindow = useCalls((s) => s.sharedWindow);
  const reconnecting = useCalls((s) => s.reconnecting);
  const windowShareAvailable = useCalls((s) => s.windowShareAvailable);
  const windowShareBusy = useCalls((s) => s.windowShareBusy);
  const windowShareError = useCalls((s) => s.windowShareError);
  const canShareWindow =
    video &&
    !lacksSystemWindowPicker() &&
    phase === "connected" &&
    windowShareAvailable &&
    !!navigator.mediaDevices?.getDisplayMedia;

  const clearEnded = useCalls((s) => s.clearEnded);
  const failureKind = useCalls((s) => s.failureKind);
  const retryTarget = useCalls((s) => s.retryTarget);
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const callsEnabled = useSettings((s) => s.callsEnabled);
  const [retryUnavailable, setRetryUnavailable] =
    useState<typeof retryTarget>(null);
  if (
    retryUnavailable &&
    (retryUnavailable !== retryTarget || phase !== "idle")
  )
    setRetryUnavailable(null);
  const canRetry =
    callsEnabled &&
    retryTarget?.owner === owner &&
    retryTarget?.generation === generation;
  const retry = () => {
    if (!retryTarget || !canRetry) return;
    const { target, video } = retryTarget;
    const deviceIds = callDeviceIds(target.accountId);
    if (!deviceIds.length) {
      setRetryUnavailable(retryTarget);
      return;
    }
    setRetryUnavailable(null);
    void useCalls
      .getState()
      .startCall({ ...target, deviceIds }, video, callDeviceIds);
  };

  useCallTone(phase);

  // Auto-dismiss the terminal note (declined / busy / failed) after a moment.
  useEffect(() => {
    if (phase === "idle" && endedReason && endedReason !== "failed") {
      const id = setTimeout(() => clearEnded(), 3500);
      return () => clearTimeout(id);
    }
  }, [phase, endedReason, error, clearEnded]);

  // Call signaling can discover an older peer after the button was enabled.
  // Promote that failure to the shared banner so the user gets the same update
  // guidance as channel, file, and message operations.
  useEffect(() => {
    if (error && clientCompatibilityIssue(error))
      useChat.getState().setError(error);
  }, [error]);

  const note = error
    ? error
    : endedReason === "answeredElsewhere"
      ? t("call.answeredElsewhere")
      : endedReason === "decline"
        ? t("call.declined")
        : endedReason === "busy"
          ? t("call.busy")
          : endedReason === "disabled"
            ? t("call.peerCallsDisabled")
            : t("call.failed");

  useEffect(() => {
    if (phase === "connected") void CallWhiteboard.warm();
  }, [phase]);
  const boardPhase = useCallWhiteboard((s) => s.phase);
  const boardId = useCallWhiteboard((s) => s.boardId);
  // One local, unsent label per board. Never include it in drawings or exports.
  const [pendingLabel, resetPendingLabel] = useState(() => ({
    boardId,
    current: "",
  }));
  if (pendingLabel.boardId !== boardId)
    resetPendingLabel({ boardId, current: "" });
  const [collapsedBoard, setCollapsedBoard] = useState<string | null>(null);
  const boardAction = useRef<"reopen" | "collapse" | null>(null);
  const boardOpen =
    boardPhase === "ended" ||
    boardPhase === "ending" ||
    (phase === "connected" && boardPhase === "active");
  const boardVisible =
    boardOpen &&
    (boardPhase !== "active" || collapsedBoard !== boardId) &&
    phase !== "incoming";
  const hasMarks = useCallWhiteboard((s) => s.objects.length > 0);
  const [strokeBoard, setStrokeBoard] = useState<string | null>(null);
  if (strokeBoard && strokeBoard !== boardId) setStrokeBoard(null);
  const incomingSketch =
    phase === "incoming" &&
    boardPhase === "ended" &&
    (hasMarks ||
      !!pendingLabel.current ||
      (!!strokeBoard && strokeBoard === boardId));
  const incomingControls = (saving: boolean) => (
    <>
      <Button
        onClick={() => {
          callSurface.current?.focus({ preventScroll: true });
          void accept();
        }}
        disabled={saving}
        data-testid="call-accept"
        className="gap-2 bg-signal text-white hover:bg-signal/90"
      >
        <PhoneIncoming className="h-4 w-4" />
        {t("call.accept")}
      </Button>
      <Button
        onClick={() => decline()}
        data-testid="call-decline"
        variant="destructive"
        className="gap-2"
      >
        <PhoneOff className="h-4 w-4" />
        {t("call.decline")}
      </Button>
    </>
  );
  const who = rosterName || peerName || t("call.unknown");
  // The caller's name is only trustworthy when it comes from our roster (keyed by the
  // authenticated device id). For an unknown caller the name is self-asserted, so show the
  // authenticated id fingerprint alongside it so it can be cross-checked.
  const unverifiedCaller = !rosterName && phase === "incoming";
  const remoteHasVideo = (remoteStream?.getVideoTracks().length ?? 0) > 0;
  const callId = useCalls((s) => s.callId);
  const lastCallControl = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (
      lastCallControl.current &&
      !lastCallControl.current.isConnected &&
      document.activeElement === document.body &&
      document.hasFocus()
    ) {
      lastCallControl.current = null;
      callSurface.current?.focus({ preventScroll: true });
    }
  }, [phase, remoteHasVideo, sharedWindow, boardVisible]);
  const sharingFocused = useRef(false);
  useEffect(() => {
    if (sharedWindow || canShareWindow || !sharingFocused.current) return;
    sharingFocused.current = false;
    if (document.activeElement === document.body)
      callSurface.current?.focus({ preventScroll: true });
  }, [sharedWindow, canShareWindow]);
  const callSurface = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const action = boardAction.current;
    if (!action) return;
    boardAction.current = null;
    callSurface.current
      ?.querySelector<HTMLButtonElement>(`[data-board-action="${action}"]`)
      ?.focus({ preventScroll: true });
  }, [boardVisible, boardId]);
  const priorFocus = useRef<HTMLElement | null>(null);
  const expandButton = useRef<HTMLButtonElement>(null);
  const defaults = {
    callId,
    expanded: false,
    actualSize: false,
    compactPreviewHidden: false,
    expandedPreviewHidden: true,
  };
  const [view, setView] = useState(defaults);
  if (view.callId !== callId) setView(defaults);
  const { actualSize } = view;
  const canExpand = phase === "connected" && remoteHasVideo && !boardVisible;
  const expanded = canExpand && view.expanded;
  const hasPreview = !!sharedWindow || (!!localStream && hasVideo && camOn);
  const previewKey = expanded
    ? "expandedPreviewHidden"
    : "compactPreviewHidden";
  const previewHidden = view[previewKey];
  useEffect(() => {
    if (!expanded) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        setView((previous) => ({ ...previous, expanded: false }));
        expandButton.current?.focus();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [expanded]);
  const ringing = phase === "incoming" || phase === "outgoing";
  const kindLabel = video ? t("call.video") : t("call.voice");

  return (
    <>
      <AnimatePresence>
        {phase === "idle" && endedReason && endedReason !== "failed" && (
          <motion.div
            key="call-note"
            role="status"
            initial={{
              opacity: 0,
              transform: motionOK
                ? "translateY(6px) translateX(-50%)"
                : "translateX(-50%)",
            }}
            animate={{
              opacity: 1,
              transform: motionOK
                ? "translateY(0px) translateX(-50%)"
                : "translateX(-50%)",
            }}
            exit={{
              opacity: 0,
              transform: motionOK
                ? "translateY(6px) translateX(-50%)"
                : "translateX(-50%)",
            }}
            transition={{ duration: motionOK ? 0.12 : 0.08, ease }}
            className="fixed bottom-4 left-1/2 z-[51]"
          >
            <div className="rounded-md border bg-card px-4 py-2 text-sm shadow-elevation">
              {note}
            </div>
          </motion.div>
        )}
      </AnimatePresence>
      {(phase !== "idle" || boardVisible) && (
        <CallModal.Root open>
          <CallModal.Content
            asChild
            aria-describedby={undefined}
            onOpenAutoFocus={(event) => {
              event.preventDefault();
              priorFocus.current =
                document.activeElement instanceof HTMLElement
                  ? document.activeElement
                  : null;
              callSurface.current?.focus({ preventScroll: true });
            }}
            onCloseAutoFocus={(event) => {
              preserveNewerFocusOnClose(event);
              if (event.defaultPrevented) return;
              event.preventDefault();
              if (priorFocus.current?.isConnected)
                priorFocus.current.focus({ preventScroll: true });
            }}
            onEscapeKeyDown={(event) => event.preventDefault()}
            onInteractOutside={(event) => event.preventDefault()}
          >
            <motion.div
              ref={callSurface}
              onFocusCapture={(event) => {
                lastCallControl.current = event.target;
              }}
              tabIndex={-1}
              key="call-surface"
              aria-label={`${kindLabel} · ${who}`}
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              transition={{ duration: motionOK ? 0.16 : 0.08, ease }}
              className="fixed inset-0 z-50 flex items-center justify-center bg-black/70"
            >
              <motion.div
                initial={{
                  opacity: 0,
                  transform: motionOK ? "scale(.985)" : "none",
                }}
                animate={{
                  opacity: 1,
                  transform: motionOK ? "scale(1)" : "none",
                }}
                transition={{ duration: motionOK ? 0.18 : 0.08, ease }}
                className={cn(
                  "flex flex-col overflow-y-auto bg-card",
                  expanded
                    ? "h-dvh w-full"
                    : "max-h-[96dvh] w-[min(92vw,720px)] rounded-xl border shadow-elevation-lg",
                )}
              >
                <CallModal.Title className="sr-only">
                  {kindLabel} · {who}
                </CallModal.Title>
                <span aria-live="polite" aria-atomic="true" className="sr-only">
                  {phase !== "idle" &&
                    t(
                      phase === "outgoing" && remoteRinging
                        ? "call.ringing"
                        : STATUS_KEY[phase],
                    )}
                </span>
                {/* Stage: remote video (or a glyph for ringing / audio-only), local PiP. */}
                <div
                  className={
                    boardVisible
                      ? "contents"
                      : cn(
                          "relative w-full bg-black",
                          expanded
                            ? "min-h-24 flex-1"
                            : "aspect-video shrink-0",
                        )
                  }
                >
                  {/* Audio-only calls still need a player for the remote sound. */}
                  {phase === "connected" && remoteStream && (
                    <div
                      className={
                        boardVisible
                          ? "contents"
                          : cn(
                              "absolute inset-0",
                              expanded && actualSize
                                ? "overflow-auto overscroll-none"
                                : "overflow-clip",
                            )
                      }
                      tabIndex={
                        !boardVisible && expanded && actualSize ? 0 : undefined
                      }
                      aria-label={
                        expanded && actualSize
                          ? t("call.actualSize")
                          : undefined
                      }
                      role={expanded && actualSize ? "region" : undefined}
                    >
                      <StreamVideo
                        stream={remoteStream}
                        boardVisible={boardVisible}
                        className={cn(
                          expanded && actualSize
                            ? "h-auto w-auto max-w-none"
                            : "h-full w-full object-contain",
                          (!remoteHasVideo || boardVisible) && "hidden",
                        )}
                      />
                    </div>
                  )}
                  {!boardVisible &&
                    !(phase === "connected" && remoteHasVideo) && (
                      <div className="flex h-full w-full flex-col items-center justify-center gap-2 text-white">
                        {peerId && (
                          <IdentityGlyph
                            seed={peerAccountId ?? peerId}
                            size={84}
                            title={who}
                          />
                        )}
                        <p className="max-w-full break-words font-display text-lg font-semibold [overflow-wrap:anywhere]">
                          {who}
                        </p>
                        {unverifiedCaller && peerId && (
                          <p className="font-mono text-xs text-white/70">
                            {shortId(peerId, 12)}
                          </p>
                        )}
                        <p className="text-sm text-white/70">
                          {phase === "connecting" && (
                            <span aria-hidden="true" className="call-wave">
                              <i />
                              <i />
                              <i />
                              <i />
                              <i />
                            </span>
                          )}
                          {t(
                            phase === "outgoing" && remoteRinging
                              ? "call.ringing"
                              : STATUS_KEY[phase],
                          )}{" "}
                          · {kindLabel}
                        </p>
                        {phase === "connected" && !hasVideo && (
                          <p className="text-xs text-white/50">
                            {t("call.audioOnly")}
                          </p>
                        )}
                      </div>
                    )}

                  {/* Local preview (muted to avoid echo). Hidden when audio-only or camera off. */}
                  {!boardVisible && hasPreview && !previewHidden && (
                    <StreamVideo
                      stream={sharedWindow ?? localStream!}
                      muted
                      className={cn(
                        "absolute bottom-3 right-3 aspect-video w-1/4 max-w-40 rounded-lg border border-white/20 bg-black shadow-lg",
                        sharedWindow ? "object-contain" : "object-cover",
                      )}
                    />
                  )}

                  {!boardVisible &&
                    phase === "connected" &&
                    remoteHasVideo &&
                    !expanded && (
                      <div
                        title={who}
                        className="absolute left-3 top-3 max-w-[85%] truncate rounded-full bg-black/50 px-3 py-1 text-sm text-white"
                      >
                        {who}
                      </div>
                    )}

                  {!boardVisible && sharedWindow && (
                    <span
                      role="status"
                      className="absolute bottom-3 left-3 rounded-md bg-black/80 px-2 py-1 text-xs text-white"
                    >
                      {t("call.windowSharing")}
                    </span>
                  )}
                </div>

                {boardVisible && sharedWindow && (
                  <p role="status" className="px-4 py-1 text-center text-sm">
                    {t("call.windowSharing")}
                  </p>
                )}
                {boardOpen && (
                  <CallWhiteboard
                    onStrokeChange={(pending) =>
                      setStrokeBoard(pending ? boardId : null)
                    }
                    pendingLabel={{
                      value: pendingLabel.current,
                      change: (current) =>
                        resetPendingLabel({ boardId, current }),
                    }}
                    hidden={!boardVisible}
                    incomingControls={
                      incomingSketch ? incomingControls : undefined
                    }
                    key={boardId}
                    onCollapse={() => {
                      boardAction.current = "reopen";
                      setCollapsedBoard(boardId);
                    }}
                  />
                )}
                {reconnecting && (
                  <p role="status" className="px-4 pt-3 text-center text-sm">
                    {t("call.reconnecting")}
                  </p>
                )}
                {phase === "connected" &&
                  !reconnecting &&
                  !sharedWindow &&
                  (!video || !canShareWindow || lacksSystemWindowPicker()) && (
                    <p className="px-4 pt-3 text-center text-sm text-muted-foreground">
                      {t(
                        lacksSystemWindowPicker()
                          ? "call.windowPickerUnavailableMac"
                          : !video
                            ? "call.shareVideoHint"
                            : "call.shareUnavailable",
                      )}
                    </p>
                  )}
                {phase === "connected" &&
                  video &&
                  localStream &&
                  !hasVideo &&
                  isMacOverlay() && (
                    <div className="flex justify-center empty:hidden">
                      <PermissionLink target="camera" onlyWhenDenied />
                    </div>
                  )}
                {windowShareError === "shareNotStarted" ? (
                  <div className="flex flex-wrap items-center justify-center gap-2 px-4 pt-3 text-center text-sm text-muted-foreground">
                    <p role="status">
                      {t(
                        isMacOverlay()
                          ? "call.shareNotStartedMac"
                          : "call.shareNotStarted",
                      )}
                    </p>
                    <PermissionLink target="screen" />
                  </div>
                ) : (
                  windowShareError && (
                    <p
                      role="alert"
                      className="px-4 pt-3 text-sm text-destructive"
                    >
                      {t(
                        windowShareError === "restoreFailed" &&
                          (reconnecting || windowShareBusy)
                          ? "call.restoreWaiting"
                          : `call.${windowShareError}`,
                      )}
                    </p>
                  )
                )}
                {/* Controls. */}
                {phase !== "idle" && !incomingSketch && (
                  <div className="flex flex-wrap items-center justify-center gap-2 p-4">
                    {phase === "connected" && !boardVisible && (
                      <CallWhiteboardEntry
                        name={who}
                        reopen={() => {
                          boardAction.current = "collapse";
                          setCollapsedBoard(null);
                        }}
                      />
                    )}
                    {canExpand && (
                      <Button
                        variant="secondary"
                        aria-pressed={expanded}
                        data-testid="call-expand"
                        ref={expandButton}
                        onClick={() =>
                          setView({
                            ...view,
                            expanded: !expanded,
                            actualSize: false,
                            expandedPreviewHidden: true,
                          })
                        }
                      >
                        {expanded ? <Minimize2 /> : <Maximize2 />}
                        {t(expanded ? "call.restoreView" : "call.expandView")}
                      </Button>
                    )}
                    {expanded && (
                      <Button
                        variant="secondary"
                        aria-pressed={actualSize}
                        onClick={() =>
                          setView({ ...view, actualSize: !actualSize })
                        }
                      >
                        {t(actualSize ? "call.fitView" : "call.actualSize")}
                      </Button>
                    )}
                    {hasPreview && canExpand && (
                      <Button
                        variant="secondary"
                        size="icon"
                        aria-label={t(
                          previewHidden
                            ? "call.showPreview"
                            : "call.hidePreview",
                        )}
                        title={t(
                          previewHidden
                            ? "call.showPreview"
                            : "call.hidePreview",
                        )}
                        onClick={() =>
                          setView({ ...view, [previewKey]: !previewHidden })
                        }
                      >
                        <PictureInPicture2 />
                      </Button>
                    )}
                    {phase === "incoming" ? (
                      incomingControls(
                        boardPhase === "ending" &&
                          (hasMarks ||
                            !!pendingLabel.current ||
                            (!!strokeBoard && strokeBoard === boardId)),
                      )
                    ) : (
                      <>
                        {!ringing && (
                          <>
                            <Button
                              variant="secondary"
                              size="icon"
                              onClick={() => toggleMic()}
                              aria-label={
                                micOn ? t("call.mute") : t("call.unmute")
                              }
                              title={micOn ? t("call.mute") : t("call.unmute")}
                              data-testid="call-toggle-mic"
                            >
                              {micOn ? (
                                <Mic className="h-4 w-4" />
                              ) : (
                                <MicOff className="h-4 w-4" />
                              )}
                            </Button>
                            {hasVideo && !sharedWindow && (
                              <Button
                                variant="secondary"
                                size="icon"
                                aria-busy={windowShareBusy}
                                disabled={
                                  windowShareBusy ||
                                  (windowShareError === "restoreFailed" &&
                                    reconnecting)
                                }
                                onClick={() => toggleCam()}
                                aria-label={
                                  camOn
                                    ? t("call.cameraOff")
                                    : t("call.cameraOn")
                                }
                                title={
                                  camOn
                                    ? t("call.cameraOff")
                                    : t("call.cameraOn")
                                }
                                data-testid="call-toggle-cam"
                              >
                                {camOn ? (
                                  <VideoIcon className="h-4 w-4" />
                                ) : (
                                  <VideoOff className="h-4 w-4" />
                                )}
                              </Button>
                            )}
                          </>
                        )}
                        {(sharedWindow || canShareWindow) && (
                          <Button
                            variant="secondary"
                            aria-disabled={windowShareBusy}
                            aria-busy={windowShareBusy}
                            onClick={() => {
                              const call = useCalls.getState();
                              if (
                                call.windowShareBusy ||
                                (!sharedWindow && call.phase !== "connected") ||
                                call.sharedWindow !== sharedWindow
                              )
                                return;
                              void (sharedWindow
                                ? call.stopWindowShare()
                                : call.startWindowShare());
                            }}
                            onFocus={() => {
                              sharingFocused.current = true;
                            }}
                            onBlur={() => {
                              sharingFocused.current = false;
                            }}
                            data-testid="call-window-share"
                            className="gap-2"
                          >
                            <MonitorUp className="h-4 w-4" aria-hidden="true" />
                            {windowShareBusy && (
                              <span role="status">{t("common.loading")}</span>
                            )}
                            {t(
                              sharedWindow
                                ? "call.stopWindowShare"
                                : "call.shareWindow",
                            )}
                          </Button>
                        )}
                        <Button
                          onClick={() => hangup()}
                          variant="destructive"
                          className={cn("gap-2", ringing && "px-6")}
                          data-testid="call-hangup"
                        >
                          <PhoneOff className="h-4 w-4" />
                          {ringing ? t("call.cancel") : t("call.hangup")}
                        </Button>
                      </>
                    )}
                  </div>
                )}
              </motion.div>
            </motion.div>
          </CallModal.Content>
        </CallModal.Root>
      )}
      <CallConnectionNotice
        open={phase === "idle" && !boardVisible && endedReason === "failed"}
        onOpenChange={(open) => {
          if (!open) {
            clearEnded();
            setRetryUnavailable(null);
          }
        }}
        unavailable={!!retryUnavailable && retryUnavailable === retryTarget}
        failureKind={failureKind}
        video={retryTarget?.video ?? video}
        detail={error}
        onRetry={canRetry ? retry : undefined}
      />
    </>
  );
}
