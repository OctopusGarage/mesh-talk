import { useId, useEffect, useRef, useState } from "react";
import {
  Camera,
  RotateCcw,
  ScanLine,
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

/** One opening owns its stream and still image; only confirmation exports a File. */
export function CameraCaptureDialog({
  onCancel,
  onConfirm,
  onPickImage,
}: {
  onCancel: () => void;
  onConfirm: (file: File) => void;
  onPickImage: () => void;
}) {
  const { t } = useTranslation();
  const pickerId = useId();
  const video = useRef<HTMLVideoElement>(null);
  const stream = useRef<MediaStream | null>(null);
  const generation = useRef(0);
  const encoding = useRef(false);

  // Enumerated + classified devices. Populated once after first permission grant.
  const [devices, setDevices] = useState<ScoredDevice[]>([]);
  // The device the user has picked (empty string = "let us choose").
  const [deviceId, setDeviceId] = useState("");
  // Whether we have resolved to an active stream.
  const [ready, setReady] = useState(false);
  const [busy, setBusy] = useState(false);
  const [mirrored, setMirrored] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [photo, setPhoto] = useState<File | null>(null);
  const [photoUrl, setPhotoUrl] = useState<string | null>(null);
  // Incremented to trigger a fresh acquisition attempt.
  const [attempt, setAttempt] = useState(0);

  function release() {
    stream.current?.getTracks().forEach((track) => track.stop());
    stream.current = null;
    if (video.current) video.current.srcObject = null;
  }

  // ── Acquisition ────────────────────────────────────────────────────────────
  useEffect(() => {
    if (photo) return;
    const token = ++generation.current;
    let alive = true;
    setReady(false);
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
              video: videoConstraints,
            });
            break;
          } catch (err) {
            lastError = err;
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

        stream.current = acquired;
        const activeTrack = acquired.getVideoTracks()[0];
        setMirrored(activeTrack?.getSettings().facingMode === "user");

        // ④ Watch for mid-session track loss (e.g. user dismisses the iPhone
        //    Continuity Camera prompt). Recover to the built-in instead of
        //    leaving a black screen. Only wire if addEventListener is present
        //    (the type is optional in the WebRTC spec; also protects tests).
        if (activeTrack && typeof activeTrack.addEventListener === "function") {
          activeTrack.addEventListener(
            "ended",
            () => {
              if (!alive || token !== generation.current) return;
              release();
              setReady(false);
              setError("disconnected");
              setAttempt((v) => v + 1);
            },
            { once: true },
          );
        }

        if (video.current) {
          video.current.srcObject = acquired;
          await video.current.play();
        }
        if (!alive) return;

        // ⑤ Re-enumerate after permission grant: device labels are hidden until
        //    after the first successful getUserMedia on most browsers.
        const labelledInputs = await navigator.mediaDevices
          .enumerateDevices()
          .catch(() => preInputs);
        if (!alive) return;
        const videoDevices = labelledInputs
          .filter((d) => d.kind === "videoinput")
          .map(classifyDevice);
        setDevices(videoDevices);
      } catch (failure) {
        if (!alive) return;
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
  }, [attempt, deviceId, photo]);

  // ── Photo URL lifecycle ─────────────────────────────────────────────────────
  useEffect(() => {
    if (!photo) {
      setPhotoUrl(null);
      return;
    }
    const url = URL.createObjectURL(photo);
    setPhotoUrl(url);
    return () => URL.revokeObjectURL(url);
  }, [photo]);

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
          encoding.current = false;
          if (token !== generation.current) return;
          setBusy(false);
          if (!blob) {
            setError("captureFailed");
            return;
          }
          release();
          setReady(false);
          setPhoto(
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
        className="max-w-2xl gap-3"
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
        <DialogTitle>{t("cameraCapture.title")}</DialogTitle>
        <DialogDescription className="sr-only">
          {t(photo ? "cameraCapture.review" : "cameraCapture.hint")}
        </DialogDescription>

        {/* ── Device picker ───────────────────────────────────────────────── */}
        {!photo && hasMultipleDevices && (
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
                      disabled={busy}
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

        {/* ── Preview / photo area ─────────────────────────────────────────── */}
        <div className="relative flex w-full aspect-[4/3] max-h-[55dvh] items-center justify-center overflow-hidden rounded-lg bg-black text-white">
          {photo && photoUrl ? (
            <img
              data-testid="camera-photo"
              src={photoUrl}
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
                "h-full w-full object-contain transition-transform duration-300",
                mirrored && "-scale-x-100",
              )}
            />
          )}

          {/* Loading state */}
          {!photo && !ready && !error && (
            <p role="status" className="absolute px-6 text-center text-sm">
              {t("cameraCapture.starting")}
            </p>
          )}

          {/* In-stream switch button: appears when ready + multiple cameras */}
          {!photo && ready && hasMultipleDevices && (
            <button
              type="button"
              aria-label={t("cameraCapture.switchCamera")}
              data-testid="camera-switch"
              disabled={busy}
              onClick={() => {
                const currentIndex = devices.findIndex(
                  (d) => d.deviceId === activeDeviceId,
                );
                const next = devices[(currentIndex + 1) % devices.length];
                setDeviceId(next.deviceId);
              }}
              className="absolute bottom-3 right-3 flex h-9 w-9 items-center justify-center rounded-full bg-black/50 text-white backdrop-blur-sm transition-all duration-150 hover:bg-black/70 disabled:opacity-40"
            >
              <SwitchCamera className="h-4 w-4" />
            </button>
          )}
        </div>

        {/* ── Error banner ─────────────────────────────────────────────────── */}
        {error && (
          <p role="alert" className="text-sm text-destructive">
            {t(`cameraCapture.${error}`, {
              defaultValue: t("cameraCapture.unavailable"),
            })}
          </p>
        )}

        {/* ── Action row ───────────────────────────────────────────────────── */}
        <div className="flex flex-wrap items-center justify-end gap-2">
          {photo ? (
            <>
              <Button
                variant="outline"
                data-testid="camera-retake"
                onClick={() => {
                  setPhoto(null);
                  setAttempt((value) => value + 1);
                }}
              >
                <RotateCcw className="h-4 w-4" />
                {t("cameraCapture.retake")}
              </Button>
              <Button
                data-testid="camera-use-photo"
                onClick={() => onConfirm(photo)}
              >
                {t("cameraCapture.usePhoto")}
              </Button>
            </>
          ) : (
            <>
              <Button
                variant="outline"
                data-testid="camera-pick-image"
                onClick={onPickImage}
              >
                {t("cameraCapture.choosePhoto")}
              </Button>
              {error && (
                <Button
                  variant="outline"
                  onClick={() => setAttempt((value) => value + 1)}
                >
                  {t("cameraCapture.retry")}
                </Button>
              )}
              <Button
                data-testid="camera-shutter"
                disabled={!ready || busy || !!error}
                onClick={capture}
              >
                <Camera className="h-4 w-4" />
                {t(busy ? "cameraCapture.capturing" : "cameraCapture.title")}
              </Button>
            </>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
