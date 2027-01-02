import { AppSelect } from "@/components/ui/app-select";
import { HostPermissionRecovery } from "./DevicePermissions";
import { LinkedClipboard } from "./LinkedClipboard";
import { supportsLinkedInputHost } from "@/lib/platform";
import { captureInput } from "./linkedInputEvents";
import { RemoteViewStage } from "@/features/chat/FeatureStage";
import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useChat } from "@/store/chat";
import { linkedDeadline } from "@/store/linkedControl";
import { LinkedView, type ViewState } from "@/store/linkedView";

export function LinkedViewDialog({
  owner,
  peer,
  name,
  host,
  requestInput = false,
  allowed,
  unavailable,
  dismiss,
}: {
  owner: string;
  peer: string;
  name?: string;
  host: boolean;
  requestInput?: boolean;
  allowed: boolean;
  unavailable?:
    | "linkedView.callsOff"
    | "linkedView.devicesFailed"
    | "linkDevice.deviceUnavailable";
  dismiss: () => void;
}) {
  const { t } = useTranslation();
  const localDevice = useChat((state) => state.myId);
  const session = useRef<LinkedView | null>(null);
  const cancelPending = useRef<() => void>(() => {});
  const [recovering, setRecovering] = useState(false);
  const revoked = useRef(false);
  const video = useRef<HTMLVideoElement>(null);
  const stopButton = useRef<HTMLButtonElement>(null);
  // Replacement visits can only reuse the permission actually active on the previous screen.
  const lastControl = useRef<boolean | undefined>(undefined);
  const [changing, setChanging] = useState(false);
  const [unchanged, setUnchanged] = useState(false);
  const [monitor, setMonitor] = useState(0);
  const [attempt, setAttempt] = useState(0);
  const [actualSize, setActualSize] = useState(false);
  const [resolution, setResolution] = useState("");
  const [
    {
      phase,
      stream,
      route,
      control,
      controlPending,
      choosingDisplay,
      requested,
      canChangeDisplay,
      endReason,
      videoFailure,
      monitors,
    },
    setState,
  ] = useState<ViewState>({
    phase: host ? "waiting" : "connecting",
  });
  useLayoutEffect(() => {
    if (!allowed || revoked.current) {
      revoked.current = true;
      setState({ phase: "ended" });
      return;
    }
    setChanging(false);
    setUnchanged(false);
    let disposed = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let unwatch: (() => void) | undefined;
    let pending: (() => void) | undefined;
    const cancel = () => {
      clearTimeout(timer);
      unwatch?.();
      unwatch = undefined;
      if (pending) window.removeEventListener("online", pending);
      pending = undefined;
      document.removeEventListener("visibilitychange", cancel);
      setRecovering(false);
    };
    cancelPending.current = cancel;
    let retries = 0;
    const start = (input: boolean, retry: boolean) => {
      let watching = false;
      let controlling = false;
      const view = new LinkedView(
        peer,
        owner,
        host,
        (next) => {
          if (disposed || session.current !== view) return;
          setState(next);
          if (next.phase !== "sharing") setUnchanged(false);
          if (next.phase === "viewing") {
            watching = true;
            controlling = !!next.control;
            lastControl.current = controlling;
          }
          if (
            host ||
            retries >= 3 ||
            !watching ||
            next.endReason !== "connectionLost" ||
            document.hidden
          )
            return;
          // The previous visit has already released all input and media. A new
          // session must repeat membership, local verification and host admission.
          const deadline = linkedDeadline(30000);
          const resume = () => {
            if (pending !== resume) return;
            if (navigator.onLine === false && deadline.remaining() > 0) {
              clearTimeout(timer);
              timer = setTimeout(cancel, deadline.remaining());
              return;
            }
            cancel();
            if (
              !disposed &&
              !revoked.current &&
              !document.hidden &&
              deadline.remaining() > 0 &&
              session.current === view
            ) {
              retries++;
              start(controlling, true);
            }
          };
          setRecovering(true);
          unwatch = view.watchRecovery(() => {
            cancel();
            setState({ phase: "ended", endReason: "peerEnded" });
          });
          pending = resume;
          timer = setTimeout(resume, 2500 * 2 ** retries);
          window.addEventListener("online", resume);
          document.addEventListener("visibilitychange", cancel);
        },
        undefined,
        input,
        monitor,
      );
      session.current = view;
      setActualSize(false);
      setState({ phase: host ? "waiting" : "connecting" });
      if (!view.start()) setState({ phase: "failed" });
      else if (retry && input) void view.verify();
    };
    start(requestInput && lastControl.current !== false, false);
    return () => {
      disposed = true;
      cancel();
      const view = session.current;
      session.current = null;
      view?.close();
    };
  }, [owner, peer, host, allowed, requestInput, attempt, monitor]);
  useLayoutEffect(() => {
    const el = video.current;
    if (!el || !stream) return;
    const resize = () => {
      if (el.srcObject !== stream) return;
      const { videoWidth, videoHeight } = el;
      setResolution(
        videoWidth && videoHeight ? videoWidth + " × " + videoHeight : "",
      );
    };
    el.addEventListener("resize", resize);
    el.addEventListener("loadeddata", resize);
    el.srcObject = stream;
    return () => {
      el.removeEventListener("resize", resize);
      el.removeEventListener("loadeddata", resize);
      setResolution("");
      el.srcObject = null;
    };
  }, [stream]);
  useLayoutEffect(() => {
    const el = video.current;
    const view = session.current;
    if (!control || !el || !view || host) return;
    return captureInput(
      el,
      (input) => view.input(input),
      () => view.close(),
    );
  }, [control, host, stream]);
  const stop = () => {
    cancelPending.current();
    session.current?.close();
    dismiss();
  };
  const approve = (button: HTMLButtonElement, input?: boolean) => {
    const focused = document.activeElement === button;
    // Open the system picker in the original gesture. The approval buttons
    // disappear while it is open, so keep keyboard focus on Cancel.
    if (input) void session.current?.approve(true);
    else void session.current?.approve();
    if (focused) stopButton.current?.focus();
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) stop();
      }}
    >
      <DialogContent className={stream ? "max-w-[90vw]" : undefined}>
        <DialogTitle className="flex flex-wrap items-center gap-2">
          {t(
            requestInput &&
              (phase === "viewing"
                ? control || controlPending
                : lastControl.current !== false)
              ? "linkedView.control"
              : host
                ? "linkedView.host"
                : "linkedView.view",
          )}
          <RemoteViewStage />
        </DialogTitle>
        <DialogDescription className="break-all font-mono">
          {name && <span className="block font-sans">{name}</span>}
          {peer}
          {host && phase === "approve" && (
            <span className="block break-normal font-sans">
              {t("linkedView.checkRequester")}
            </span>
          )}
        </DialogDescription>
        {!host && localDevice && (
          <details className="text-sm">
            <DisclosureSummary className="cursor-pointer">
              {t("personal.thisDevice")}
            </DisclosureSummary>
            <code data-requester-id="" className="block select-text break-all">
              {localDevice}
            </code>
          </details>
        )}
        <p role="status" className="[overflow-wrap:anywhere]">
          {choosingDisplay && (
            <span className="block">{t("linkedView.choose")}</span>
          )}
          {controlPending && !recovering
            ? t("linkedView.control") + " · " + t("call.connecting")
            : t(
                recovering
                  ? "linkedView.reconnectingVisit"
                  : control
                    ? "linkedView.controlActive"
                    : requested && supportsLinkedInputHost()
                      ? "linkedView.request"
                      : phase === "viewing" && requestInput
                        ? "linkedView.readOnly"
                        : phase === "waiting" && supportsLinkedInputHost()
                          ? "linkedView.waitingControl"
                          : phase === "connecting"
                            ? "call.connecting"
                            : `linkedView.${videoFailure ?? endReason ?? phase}`,
                { peer: name ? name + " (" + peer + ")" : peer },
              )}
          {!allowed && unavailable && (
            <span className="block">{t(unavailable)}</span>
          )}
          {route && (
            <>
              {" "}
              ·{" "}
              {route === "turn"
                ? "TURN"
                : t(
                    route === "mapped"
                      ? "direct.mappedShort"
                      : "direct.directShort",
                  )}
            </>
          )}
          {phase === "viewing" && resolution && <> · {resolution}</>}
        </p>
        {host && allowed && phase === "failed" && (
          <HostPermissionRecovery reason={endReason} />
        )}
        {((requested && supportsLinkedInputHost()) ||
          phase === "verify" ||
          (requestInput &&
            lastControl.current !== false &&
            phase === "failed" &&
            !endReason &&
            !videoFailure)) && <p>{t("linkedView.inputDetail")}</p>}
        {stream && (
          <div
            className="min-w-0 max-h-[66vh] overflow-auto overscroll-none bg-black"
            role="region"
            aria-label={t("linkedView.view")}
            tabIndex={actualSize ? 0 : undefined}
          >
            <video
              className={
                actualSize
                  ? "h-auto w-auto max-w-none"
                  : "max-h-[66vh] w-full object-contain"
              }
              autoPlay
              muted
              playsInline
              ref={video}
              tabIndex={control ? 0 : undefined}
              aria-label={
                control ? t("linkedView.controlActive") : t("linkedView.view")
              }
              onLoadedData={(event) =>
                session.current?.firstFrame(stream, event.currentTarget)
              }
              onError={() => session.current?.playbackFailed()}
            />
          </div>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          {control && <LinkedClipboard />}
          {stream && (
            <Button
              variant="outline"
              onClick={() => setActualSize(!actualSize)}
            >
              {t(actualSize ? "call.fitView" : "call.actualSize")}
            </Button>
          )}
          <Button ref={stopButton} variant="outline" onClick={stop}>
            {t(
              choosingDisplay
                ? "common.cancel"
                : phase === "sharing"
                  ? "call.stopWindowShare"
                  : phase === "approve"
                    ? "call.decline"
                    : "common.close",
            )}
          </Button>
          {phase === "failed" &&
            videoFailure !== "playerUnsupported" &&
            allowed &&
            !revoked.current && (
              <Button
                onClick={() => {
                  cancelPending.current();
                  setAttempt((previous) => previous + 1);
                }}
              >
                {t(recovering ? "linkedView.retryNow" : "common.retry")}
              </Button>
            )}
          {phase === "verify" && (
            <Button onClick={() => void session.current?.verify()}>
              {t("linkedView.control")}
            </Button>
          )}
          {!host && phase === "viewing" && monitors && (
            <label>
              {t("linkedView.monitor")}{" "}
              <AppSelect
                value={monitor}
                onChange={(e) => {
                  session.current?.close();
                  setMonitor(Number(e.target.value));
                }}
              >
                {Array.from({ length: monitors }, (_, i) => (
                  <option value={i} key={i}>
                    {i + 1}
                  </option>
                ))}
              </AppSelect>
            </label>
          )}
          {host && phase === "sharing" && !control && canChangeDisplay && (
            <Button
              variant="outline"
              disabled={changing}
              onClick={async () => {
                const view = session.current;
                if (!view || changing) return;
                setChanging(true);
                setUnchanged(false);
                try {
                  const changed = await view.changeDisplay();
                  if (session.current === view) setUnchanged(changed === false);
                } finally {
                  if (session.current === view) setChanging(false);
                }
              }}
            >
              {t("linkedView.choose")}
            </Button>
          )}
          {unchanged && host && phase === "sharing" && (
            <p role="status">{t("linkedView.unchanged")}</p>
          )}
          {(control || controlPending) && host && (
            <Button
              variant="outline"
              onClick={(event) => {
                const focused = document.activeElement === event.currentTarget;
                session.current?.pauseInput();
                if (focused) stopButton.current?.focus();
              }}
            >
              {t("linkedView.pauseInput")}
            </Button>
          )}
          {requested && supportsLinkedInputHost() && (
            <Button onClick={(event) => approve(event.currentTarget, true)}>
              {t("linkedView.allowInput")}
            </Button>
          )}
          {phase === "approve" && (
            <Button onClick={(event) => approve(event.currentTarget)}>
              {t(
                requested && supportsLinkedInputHost()
                  ? "linkedView.onlyView"
                  : "linkedView.choose",
              )}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
