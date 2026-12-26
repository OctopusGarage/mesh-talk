import { PermissionLink } from "./DevicePermissions";
import { useCallback, useId, useEffect, useRef, useState } from "react";
import {
  Camera,
  RotateCcw,
  Video,
  Square,
  ScanLine,
  Timer,
  Laptop,
  Smartphone,
  SwitchCamera,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  recordCameraClip,
  VIDEO_SECONDS,
  videoFormat,
} from "./attachments/mediaRecording";
import { cn } from "@/lib/utils";

/**
 * Score a video input device so built-in cameras sort before external ones,
 * and Continuity Camera (the iPhone camera macOS silently promotes above the
 * built-in camera when a phone is nearby) sorts last.
 *
 * Lower score = preferred.
 */
function scoreDevice(device: MediaDeviceInfo): number {
  const label = device.label.toLowerCase();
  if (label.includes("continuity") || label.includes("iphone")) return 2;
  if (
    label.includes("built-in") ||
    label.includes("facetime") ||
    label.includes("integrated") ||
    label.includes("internal")
  )
    return 0;
  return 1;
}

const cameraIcons = {
  builtin: Laptop,
  desk: ScanLine,
  continuity: Smartphone,
  external: Camera,
};

interface ScoredDevice {
  deviceId: string;
  label: string;
  kind: keyof typeof cameraIcons;
}

// Desk View can have a custom device name with no mention of iPhone.
// This is a presentation hint only. Selection always uses the exact device ID.
function classifyDevice(device: MediaDeviceInfo): ScoredDevice {
  const score = scoreDevice(device);
  const desk =
    /\bdesk[ -]?view\b|桌上视角|桌上視角|桌面视角|桌面視角|デスクビュー|데스크뷰|vista cenital|vista superior|visualização da mesa/iu.test(
      device.label,
    );
  return {
    deviceId: device.deviceId,
    label: device.label.trim(),
    kind: desk
      ? "desk"
      : score === 0
        ? "builtin"
        : score === 2
          ? "continuity"
          : "external",
  };
}

function RecordingClock({ started }: { started: number }) {
  const [elapsed, setElapsed] = useState(0);
  useEffect(() => {
    const tick = setInterval(
      () =>
        setElapsed(
          Math.min(
            VIDEO_SECONDS,
            Math.floor((performance.now() - started) / 1000),
          ),
        ),
      1000,
    );
    return () => clearInterval(tick);
  }, [started]);
  const clock = (n: number) =>
    String(Math.floor(n / 60)).padStart(2, "0") +
    ":" +
    String(n % 60).padStart(2, "0");
  return (
    <span
      data-testid="camera-timer"
      className="absolute top-3 flex items-center gap-2 rounded-full bg-black/70 px-3 py-1 text-sm font-medium tabular-nums"
    >
      <span className="size-2 rounded-full bg-red-500" />
      {clock(elapsed)}{" "}
      <span className="text-white/75">−{clock(VIDEO_SECONDS - elapsed)}</span>
    </span>
  );
}

/** Only confirmed captures leave this dialog. */
export function CameraCaptureDialog({
  onCancel,
  onConfirm,
  onPickImage,
  allowVideo = true,
}: {
  onCancel: () => void;
  onConfirm: (file: File) => void;
  onPickImage: () => void;
  allowVideo?: boolean;
}) {
  const { t } = useTranslation();
  const pickerId = useId();
  const video = useRef<HTMLVideoElement>(null);
  const stream = useRef<MediaStream | null>(null);
  const generation = useRef(0);
  const encoding = useRef(false);
  const recording = useRef<AbortController | null>(null);
  const countdown = useRef<ReturnType<typeof setInterval> | undefined>(
    undefined,
  );
  const [delay, setDelay] = useState(0);
  const [remaining, setRemaining] = useState(0);
  const stopCountdown = useCallback(() => {
    clearInterval(countdown.current);
    countdown.current = undefined;
    setRemaining(0);
  }, []);
  function shutter() {
    if (countdown.current !== undefined) {
      stopCountdown();
      return;
    }
    const start = () => (videoMode ? void record() : capture());
    if (!delay) return start();
    const end = performance.now() + delay * 1000;
    setRemaining(delay);
    countdown.current = setInterval(() => {
      const left = Math.ceil((end - performance.now()) / 1000);
      if (left > 0) setRemaining(left);
      else {
        stopCountdown();
        start();
      }
    }, 200);
  }
  const [videoMode, setVideoMode] = useState(false);
  const [running, setRunning] = useState<{
    stop: () => void;
    started: number;
  } | null>(null);
  const [canRecord] = useState(() => !!videoFormat());

  // Enumerated + classified devices. Populated once after first permission grant.
  const [devices, setDevices] = useState<ScoredDevice[]>([]);
  // The device the user has picked (empty string = "let us choose").
  const [deviceId, setDeviceId] = useState("");
  // Whether we have resolved to an active stream.
  const [ready, setReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [mirrored, setMirrored] = useState(false);
  const [acquiring, setAcquiring] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [review, setReview] = useState<File | null>(null);
  const [reviewUrl, setReviewUrl] = useState<string | null>(null);
  const [loadedReview, setLoadedReview] = useState<string | null>(null);
  const captureButton = useRef<HTMLButtonElement>(null);
  const countdownButton = useRef<HTMLButtonElement>(null);
  const restoreCapture = useRef(false);
  useEffect(() => {
    if (running) captureButton.current?.focus();
    else if (remaining && !restoreCapture.current) {
      restoreCapture.current = true;
      countdownButton.current?.focus();
    } else if (!remaining && restoreCapture.current) {
      restoreCapture.current = false;
      if (!busy) captureButton.current?.focus();
    }
  }, [remaining, running, busy]);
  const reviewHeading = useRef<HTMLParagraphElement>(null);
  const cancelLive = useRef<HTMLButtonElement>(null);
  const returningToLive = useRef(false);
  // Incremented to trigger a fresh acquisition attempt.
  const [attempt, setAttempt] = useState(0);

  const release = useCallback(() => {
    stopCountdown();
    recording.current?.abort();
    recording.current = null;
    stream.current?.getTracks().forEach((track) => track.stop());
    stream.current = null;
    if (video.current) video.current.srcObject = null;
  }, [stopCountdown]);

  // ── Acquisition ────────────────────────────────────────────────────────────
  useEffect(() => {
    if (review) return;
    const token = ++generation.current;
    let alive = true;
    setReady(false);
    setAcquiring(true);
    setError(null);
    void (async () => {
      try {
        if (!navigator.mediaDevices?.getUserMedia)
          throw new DOMException("unsupported", "NotSupportedError");

        // ① Enumerate devices first.
        // macOS silently promotes Continuity Camera (iPhone) above the built-in
        // camera when a phone is nearby. We enumerate before requesting so we can
        // ask for the built-in explicitly, bypassing the implicit promotion.
        const preInputs = await navigator.mediaDevices
          .enumerateDevices()
          .catch(() => [] as MediaDeviceInfo[]);
        if (!alive || token !== generation.current) return;

        // ② Build acquisition candidates.
        let candidates: MediaTrackConstraints[];
        if (deviceId) {
          // User explicitly chose a device — honour it.
          candidates = [
            {
              width: { ideal: 1920 },
              height: { ideal: 1080 },
              deviceId: { exact: deviceId },
            },
          ];
        } else {
          // Auto-select: prefer built-in cameras, exclude Continuity Camera when
          // something better is available.
          const videoInputs = preInputs
            .filter((d) => d.kind === "videoinput")
            .map((d, i) => ({ raw: d, scored: scoreDevice(d), index: i }))
            .sort((a, b) => a.scored - b.scored);
          const hasBetter = videoInputs.some((d) => d.scored < 2);
          const ranked = hasBetter
            ? videoInputs.filter((d) => d.scored < 2)
            : videoInputs;
          candidates =
            ranked.length > 0
              ? ranked.map(({ raw }) => ({
                  width: { ideal: 1920 },
                  height: { ideal: 1080 },
                  deviceId: { exact: raw.deviceId },
                }))
              : [
                  {
                    width: { ideal: 1920 },
                    height: { ideal: 1080 },
                    facingMode: "user",
                  },
                ];
        }

        // ③ Try candidates in order, stopping at the first success.
        let acquired: MediaStream | null = null;
        let lastError: unknown = null;
        for (const videoConstraints of candidates) {
          if (!alive || token !== generation.current) return;
          try {
            acquired = await navigator.mediaDevices.getUserMedia({
              audio: false,
              video: videoMode
                ? {
                    ...videoConstraints,
                    width: { ideal: 1280 },
                    height: { ideal: 720 },
                    frameRate: { ideal: 30, max: 30 },
                  }
                : videoConstraints,
            });
            break;
          } catch (err) {
            lastError = err;
            if (
              err instanceof Error &&
              ["NotAllowedError", "SecurityError"].includes(err.name)
            )
              break;
          }
        }
        if (!acquired)
          throw (
            lastError ?? new DOMException("unavailable", "NotReadableError")
          );
        if (!alive || token !== generation.current) {
          acquired.getTracks().forEach((t) => t.stop());
          return;
        }

        setAcquiring(false);
        stream.current = acquired;
        const activeTrack = acquired.getVideoTracks()[0];
        setMirrored(activeTrack?.getSettings().facingMode === "user");

        // A lost track must not silently switch to a different camera.
        if (activeTrack && typeof activeTrack.addEventListener === "function") {
          activeTrack.addEventListener(
            "ended",
            () => {
              if (!alive || token !== generation.current) return;
              generation.current++;
              encoding.current = false;
              release();
              setReady(false);
              setBusy(false);
              setRunning(null);
              setError("disconnected");
            },
            { once: true },
          );
        }

        if (video.current) {
          video.current.srcObject = acquired;
          await video.current.play();
        }
        if (!alive || token !== generation.current) return;

        // ⑤ Re-enumerate after permission grant: device labels are hidden until
        //    after the first successful getUserMedia on most browsers.
        const labelledInputs = await navigator.mediaDevices
          .enumerateDevices()
          .catch(() => preInputs);
        if (!alive || token !== generation.current) return;
        const videoDevices = labelledInputs
          .filter((d) => d.kind === "videoinput")
          .map(classifyDevice);
        setDevices(videoDevices);
      } catch (failure) {
        if (!alive || token !== generation.current) return;
        release();
        const name =
          failure && typeof failure === "object" && "name" in failure
            ? (failure as { name: string }).name
            : "";
        setError(
          name === "NotAllowedError" || name === "SecurityError"
            ? "denied"
            : name === "NotFoundError"
              ? "missing"
              : name === "NotSupportedError"
                ? "unsupported"
                : "unavailable",
        );
      }
    })();
    return () => {
      alive = false;
      generation.current = token + 1;
      release();
    };
  }, [attempt, deviceId, review, videoMode, release]);

  // ── Review URL lifecycle ─────────────────────────────────────────────────────
  useEffect(() => {
    if (!review) {
      if (returningToLive.current) cancelLive.current?.focus();
      returningToLive.current = false;
      setReviewUrl(null);
      return;
    }
    reviewHeading.current?.focus();
    const url = URL.createObjectURL(review);
    setReviewUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [review]);

  // ── Capture ─────────────────────────────────────────────────────────────────
  function capture() {
    const source = video.current;
    if (
      !ready ||
      !source?.videoWidth ||
      !source.videoHeight ||
      encoding.current
    )
      return;
    encoding.current = true;
    setBusy(true);
    const token = generation.current;
    try {
      const canvas = document.createElement("canvas");
      const scale = Math.min(
        1,
        1920 / Math.max(source.videoWidth, source.videoHeight),
      );
      canvas.width = Math.max(1, Math.round(source.videoWidth * scale));
      canvas.height = Math.max(1, Math.round(source.videoHeight * scale));
      const context = canvas.getContext("2d");
      if (!context) throw new Error("canvas");
      context.drawImage(source, 0, 0, canvas.width, canvas.height);
      canvas.toBlob(
        (blob) => {
          if (token !== generation.current) return;
          encoding.current = false;
          setBusy(false);
          if (!blob) {
            setError("captureFailed");
            return;
          }
          release();
          setReady(false);
          setReview(
            new File([blob], `photo-${Date.now()}.jpg`, { type: "image/jpeg" }),
          );
        },
        "image/jpeg",
        0.9,
      );
    } catch {
      encoding.current = false;
      setBusy(false);
      setError("captureFailed");
    }
  }

  async function record() {
    const track = stream.current?.getVideoTracks()[0];
    if (!allowVideo || !track || busy || recording.current || !ready) return;
    const controller = new AbortController();
    recording.current = controller;
    setBusy(true);
    try {
      const file = await recordCameraClip(track, controller.signal, (stop) => {
        setRunning({ stop, started: performance.now() });
      });
      if (controller.signal.aborted) return;
      if (!file) throw new DOMException("Empty recording", "NotReadableError");
      setReview(file);
    } catch (failure) {
      if (controller.signal.aborted) return;
      const name = failure instanceof DOMException ? failure.name : "";
      setError(
        name === "NotAllowedError" || name === "SecurityError"
          ? "micDenied"
          : name === "NotFoundError"
            ? "missingCameraMic"
            : name === "QuotaExceededError"
              ? "tooLarge"
              : "recordFailed",
      );
    } finally {
      if (recording.current === controller) {
        recording.current = null;
        release();
        setReady(false);
        setBusy(false);
        setRunning(null);
      }
    }
  }

  // ── Derived UI state ─────────────────────────────────────────────────────────
  // Show the device picker when we know about more than one camera.
  const hasMultipleDevices = devices.length > 1;
  // The device currently in use (resolved from active stream track label, or
  // the explicitly chosen id).
  const activeDeviceId =
    deviceId ||
    (stream.current?.getVideoTracks()[0]?.getSettings().deviceId ?? "");

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) onCancel();
      }}
    >
      <DialogContent
        data-testid="camera-dialog"
        className="max-h-[94dvh] max-w-2xl gap-3 overflow-y-auto"
        onInteractOutside={(event) => event.preventDefault()}
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          document
            .querySelector<HTMLTextAreaElement>(
              '[data-testid="composer-input"]',
            )
            ?.focus();
        }}
      >
        <DialogTitle className="sr-only">
          {t("cameraCapture.device")}
        </DialogTitle>
        <DialogDescription
          ref={reviewHeading}
          data-testid="camera-instructions"
          tabIndex={-1}
          className={review ? "pe-10 text-sm" : "sr-only"}
        >
          {t(
            review
              ? videoMode
                ? "cameraCapture.videoReview"
                : "cameraCapture.review"
              : videoMode
                ? "cameraCapture.videoHint"
                : "cameraCapture.hint",
          )}
        </DialogDescription>
        {review ? null : allowVideo ? (
          <div
            className="mx-auto flex rounded-full bg-muted p-1"
            role="group"
            aria-label={t("cameraCapture.mode")}
          >
            {[false, true].map((mode) => {
              const Icon = mode ? Video : Camera;
              return (
                <button
                  type="button"
                  key={String(mode)}
                  aria-pressed={videoMode === mode}
                  data-testid={mode ? "camera-mode-video" : "camera-mode-photo"}
                  disabled={busy || !!remaining}
                  onClick={() => {
                    if (mode !== videoMode) {
                      setReady(false);
                      setVideoMode(mode);
                    }
                  }}
                  className={cn(
                    "flex items-center gap-2 rounded-full px-4 py-1.5 text-sm font-medium focus-visible:ring-2 focus-visible:ring-ring",
                    mode === videoMode
                      ? "bg-background text-foreground shadow-sm"
                      : "text-muted-foreground hover:text-foreground",
                  )}
                >
                  <Icon className="size-4" aria-hidden="true" />
                  {t(mode ? "cameraCapture.video" : "cameraCapture.photo")}
                </button>
              );
            })}
          </div>
        ) : (
          <div className="font-semibold">
            {t(videoMode ? "cameraCapture.video" : "cameraCapture.title")}
          </div>
        )}

        {/* ── Device picker ───────────────────────────────────────────────── */}
        {!review && hasMultipleDevices && (
          <div className="relative flex min-w-0 justify-center">
            <div
              className="group/picker flex max-w-full flex-wrap justify-center gap-1 rounded-xl border bg-muted/40 p-1"
              role="group"
              aria-label={t("cameraCapture.device")}
            >
              {devices.map((device, index) => {
                const isActive = activeDeviceId
                  ? device.deviceId === activeDeviceId
                  : index === 0;
                const Icon = cameraIcons[device.kind];
                const name =
                  device.label ||
                  t("cameraCapture.deviceNumber", { number: index + 1 });
                const hint = t(`cameraCapture.sources.${device.kind}`);
                const hintId = `${pickerId}-hint-${index}`;
                return (
                  <div key={device.deviceId || index} className="group/source">
                    <button
                      type="button"
                      disabled={busy || !!remaining}
                      aria-pressed={isActive}
                      aria-label={name}
                      aria-describedby={hintId}
                      onClick={() => {
                        if (!isActive) setDeviceId(device.deviceId);
                      }}
                      className={cn(
                        "flex h-10 w-12 shrink-0 items-center justify-center rounded-lg transition-colors disabled:pointer-events-none disabled:opacity-50",
                        isActive
                          ? "bg-background text-signal shadow-sm ring-1 ring-inset ring-signal/30"
                          : "text-muted-foreground hover:bg-background/60 hover:text-foreground",
                      )}
                      data-testid={`camera-device-${device.kind}`}
                    >
                      <Icon aria-hidden="true" className="size-5" />
                    </button>
                    <span
                      role="tooltip"
                      className="pointer-events-none absolute left-1/2 top-full z-10 mt-2 hidden w-max max-w-full -translate-x-1/2 rounded-lg border bg-popover px-3 py-2 text-center text-xs leading-4 text-popover-foreground shadow-elevation [overflow-wrap:anywhere] group-hover/source:block group-has-[:focus-visible]/source:block group-has-[button:hover]/picker:group-[:not(:hover)]/source:hidden"
                    >
                      <span id={hintId} className="block font-medium">
                        {hint}
                      </span>
                      <span className="block text-muted-foreground">
                        {name}
                      </span>
                    </span>
                  </div>
                );
              })}
            </div>
          </div>
        )}

        {/* ── Preview / review area ─────────────────────────────────────────── */}
        <div
          className={cn(
            "relative flex w-full max-h-[min(55dvh,calc(94dvh-16rem))] min-h-32 items-center justify-center overflow-hidden rounded-lg bg-black text-white",
            videoMode ? "aspect-video" : "aspect-[4/3]",
          )}
        >
          {review && reviewUrl && videoMode ? (
            <video
              key="playback"
              data-testid="camera-playback"
              controls
              playsInline
              preload="auto"
              onLoadedData={() => setLoadedReview(reviewUrl)}
              src={reviewUrl}
              aria-label={t("cameraCapture.video")}
              onError={() => {
                setLoadedReview(null);
                setError("recordFailed");
              }}
              className="h-full w-full object-contain"
            />
          ) : review && reviewUrl ? (
            <img
              data-testid="camera-photo"
              onLoad={() => setLoadedReview(reviewUrl)}
              onError={() => {
                setLoadedReview(null);
                setError("captureFailed");
              }}
              src={reviewUrl}
              alt={t("cameraCapture.photoAlt")}
              className="h-full w-full object-contain"
            />
          ) : (
            <video
              ref={video}
              muted
              playsInline
              autoPlay
              aria-label={t("cameraCapture.preview")}
              onLoadedData={() => setReady(true)}
              className={cn(
                "h-full w-full object-contain transition-transform duration-200 ease-out motion-reduce:transition-none",
                mirrored && "-scale-x-100",
              )}
            />
          )}

          {!review && !busy && !error && (
            <button
              type="button"
              aria-label={`${t("cameraCapture.shutterTimer")} · ${delay}s`}
              title={t("cameraCapture.shutterTimer")}
              data-testid="camera-delay"
              className="absolute left-3 top-3 flex h-9 items-center gap-1 rounded-full bg-black/60 px-3 text-sm text-white"
              disabled={!!remaining}
              onClick={() => setDelay(delay === 0 ? 3 : delay === 3 ? 10 : 0)}
            >
              <Timer className="size-4" />
              {delay > 0 && delay + "s"}
            </button>
          )}
          {!!remaining && (
            <button
              type="button"
              ref={countdownButton}
              data-testid="camera-countdown"
              aria-label={t("cameraCapture.cancelTimer")}
              className="absolute inset-0 bg-black/25 text-6xl font-semibold text-white"
              onClick={stopCountdown}
            >
              {remaining}
            </button>
          )}
          {running && <RecordingClock started={running.started} />}
          {/* Loading state */}
          {!review && !ready && !error && (
            <p role="status" className="absolute px-6 text-center text-sm">
              {t(
                acquiring
                  ? "cameraCapture.requesting"
                  : "cameraCapture.starting",
              )}
            </p>
          )}

          {/* In-stream switch button: appears when ready + multiple cameras */}
          {!review && ready && !busy && hasMultipleDevices && (
            <button
              type="button"
              aria-label={t("cameraCapture.switchCamera")}
              data-testid="camera-switch"
              disabled={busy || !!remaining}
              onClick={() => {
                const currentIndex = devices.findIndex(
                  (d) => d.deviceId === activeDeviceId,
                );
                const next = devices[(currentIndex + 1) % devices.length];
                setDeviceId(next.deviceId);
              }}
              className="absolute bottom-3 right-3 flex h-9 w-9 items-center justify-center rounded-full bg-black/50 text-white backdrop-blur-sm transition-colors duration-100 hover:bg-black/70 disabled:opacity-40"
            >
              <SwitchCamera className="h-4 w-4" />
            </button>
          )}
        </div>

        {videoMode && !review && !error && !busy && (
          <p
            className="text-center text-xs text-muted-foreground"
            role="status"
          >
            {t(
              canRecord
                ? "cameraCapture.videoHint"
                : "cameraCapture.videoUnsupported",
            )}
          </p>
        )}
        {/* ── Error banner ─────────────────────────────────────────────────── */}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {t(
              review ? "cameraCapture.reviewFailed" : `cameraCapture.${error}`,
              {
                defaultValue: t("cameraCapture.unavailable"),
              },
            )}
          </p>
        )}

        {error === "micDenied" && <PermissionLink target="microphone" />}
        {error === "denied" && (
          <div className="flex flex-wrap gap-2">
            <PermissionLink target="camera" />
          </div>
        )}
        {/* ── Action row ───────────────────────────────────────────────────── */}
        <div className="flex flex-wrap items-center justify-end gap-2">
          {!review && (
            <Button
              variant="ghost"
              ref={cancelLive}
              data-testid="camera-cancel-live"
              onClick={onCancel}
            >
              {t("common.cancel")}
            </Button>
          )}
          {review ? (
            <>
              <Button
                variant="ghost"
                data-testid="camera-cancel-review"
                onClick={onCancel}
              >
                {t("common.cancel")}
              </Button>
              <Button
                variant="outline"
                data-testid="camera-retake"
                onClick={() => {
                  returningToLive.current = true;
                  setLoadedReview(null);
                  setReview(null);
                  setError(null);
                  setAttempt((value) => value + 1);
                }}
              >
                <RotateCcw className="h-4 w-4" />
                {t("cameraCapture.retake")}
              </Button>
              <Button
                data-testid={
                  videoMode ? "camera-use-video" : "camera-use-photo"
                }
                disabled={!!error || !reviewUrl || loadedReview !== reviewUrl}
                onClick={() => onConfirm(review)}
              >
                {t(
                  videoMode
                    ? "cameraCapture.useVideo"
                    : "cameraCapture.usePhoto",
                )}
              </Button>
            </>
          ) : videoMode && !error ? (
            <div className="flex flex-1 justify-center">
              <Button
                ref={captureButton}
                data-testid={running ? "camera-stop" : "camera-record"}
                variant="destructive"
                disabled={!canRecord || !ready || (busy && !running)}
                className="gap-2 rounded-full px-5"
                onClick={() => (running ? running.stop() : shutter())}
              >
                {running ? (
                  <Square className="size-3 fill-current" />
                ) : (
                  <span className="size-3 rounded-full bg-current" />
                )}
                {t(
                  remaining
                    ? "cameraCapture.cancelTimer"
                    : running
                      ? "cameraCapture.stop"
                      : busy
                        ? "cameraCapture.preparing"
                        : "cameraCapture.record",
                )}
              </Button>
            </div>
          ) : (
            <>
              <Button
                variant="outline"
                data-testid="camera-pick-image"
                onClick={onPickImage}
                disabled={!!remaining}
              >
                {t(
                  allowVideo
                    ? "cameraCapture.chooseMedia"
                    : "cameraCapture.choosePhoto",
                )}
              </Button>
              {error && (
                <Button
                  variant="outline"
                  onClick={() => {
                    cancelLive.current?.focus();
                    setAttempt((value) => value + 1);
                  }}
                >
                  {t("cameraCapture.retry")}
                </Button>
              )}
              {!videoMode && (
                <Button
                  ref={captureButton}
                  data-testid="camera-shutter"
                  disabled={!ready || busy || !!error}
                  onClick={shutter}
                >
                  <Camera className="h-4 w-4" />
                  {t(
                    remaining
                      ? "cameraCapture.cancelTimer"
                      : busy
                        ? "cameraCapture.capturing"
                        : "cameraCapture.title",
                  )}
                </Button>
              )}
            </>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
