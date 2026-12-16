import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Mic,
  Send,
  Square,
  Trash2,
  RotateCcw,
  X,
  LoaderCircle,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { recordVoiceClip } from "./attachments/voiceRecording";
import { VoiceMessage } from "./VoiceMessage";
import { selectVoice } from "./voicePlayback";
import { VOICE_SECONDS } from "@/lib/voiceMessage";

// The recorder owns the tracks. This optional meter only observes a live stream.
function RecordingTime({ stream }: { stream: MediaStream }) {
  const [seconds, setSeconds] = useState(0);
  const canvas = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const started = performance.now();
    const timer = setInterval(
      () =>
        setSeconds(
          Math.min(
            VOICE_SECONDS,
            Math.floor((performance.now() - started) / 1000),
          ),
        ),
      1000,
    );
    let context: AudioContext | undefined;
    let sample: ReturnType<typeof setInterval> | undefined;
    try {
      const node = canvas.current;
      if (
        node &&
        stream &&
        !window.matchMedia("(prefers-reduced-motion: reduce)").matches
      ) {
        const paint = node.getContext("2d");
        if (paint) {
          context = new AudioContext();
          const analyser = context.createAnalyser();
          analyser.fftSize = 512;
          context.createMediaStreamSource(stream).connect(analyser);
          const data = new Uint8Array(512);
          const bars = new Float32Array(64);
          paint.fillStyle = getComputedStyle(node).color;
          sample = setInterval(() => {
            analyser.getByteTimeDomainData(data);
            let peak = 0;
            for (const level of data)
              peak = Math.max(peak, Math.abs(level - 128));
            bars.copyWithin(0, 1);
            bars[63] = Math.max(2, Math.min(30, peak));
            paint.clearRect(0, 0, 256, 32);
            bars.forEach((h, i) =>
              paint.fillRect(i * 4, 16 - (h || 2) / 2, 2, h || 2),
            );
          }, 80);
        }
      }
    } catch {
      /* Recording remains usable without a meter. */
    }
    return () => {
      clearInterval(timer);
      clearInterval(sample);
      void context?.close().catch(() => {});
    };
  }, [stream]);
  return (
    <div className="flex min-w-32 flex-1 items-center gap-2 text-sm tabular-nums">
      <span className="size-2 shrink-0 rounded-full bg-destructive motion-safe:animate-pulse" />
      <span role="timer">
        {seconds === 60 ? "1:00" : "0:" + String(seconds).padStart(2, "0")}
      </span>
      <span className="text-xs text-muted-foreground">/ 1:00</span>
      <canvas
        aria-hidden
        ref={canvas}
        width={256}
        height={32}
        className="h-8 min-w-0 flex-1 text-signal motion-reduce:hidden"
      />
    </div>
  );
}

type Session = {
  controller: AbortController;
  stop?: () => void;
  settle?: (file: File | null) => void;
  discard?: boolean;
};
function Take({
  file,
  label,
  focus = false,
}: {
  file: File;
  label: string;
  focus?: boolean;
}) {
  const [preview, setPreview] = useState<{ file: File; url: string }>();
  useEffect(() => {
    const url = URL.createObjectURL(file);
    setPreview({ file, url });
    return () => URL.revokeObjectURL(url);
  }, [file]);
  if (preview?.file !== file) return null;
  return (
    <div
      role="group"
      aria-label={label}
      className="max-w-full rounded-lg bg-muted"
    >
      <VoiceMessage
        key={preview.url}
        fileConv=""
        focusPreview={focus}
        previewUrl={preview.url}
        seconds={Number(/^voice-note-(\d+)s/.exec(file.name)?.[1] || 1)}
        mime={file.type}
        onRight={false}
        waiting={false}
        unavailable={false}
      />
    </div>
  );
}

export function VoiceCaptureDialog({
  onCancel,
  onSend,
  initial,
  reserveDraft,
  retain,
}: {
  initial?: import("./attachments/useAttachmentIntake").VoiceTake;
  reserveDraft?: () => ((file: File | null) => void) | undefined;
  retain?: (clip: File, previous: File | null) => void;
  onCancel: () => void;
  onSend: (file: File) => Promise<boolean>;
}) {
  const { t } = useTranslation();
  const active = useRef<Session | null>(null);

  const [phase, setPhase] = useState<
    "starting" | "recording" | "finishing" | "review" | "sending"
  >(initial ? "review" : "starting");
  const [clip, setClip] = useState<File | null>(initial?.clip ?? null);
  const [error, setError] = useState("");
  const [previousTake, setPreviousTake] = useState<File | null>(
    initial?.previous ?? null,
  );
  const [confirm, setConfirm] = useState(!!initial?.previous);
  // Only explicit Send can submit. Stop and the 60-second limit always enter review.
  const live = phase === "recording";
  const sending = phase === "sending";
  const review = phase === "review";
  const choice = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (confirm && previousTake) choice.current?.focus();
  }, [confirm, previousTake]);
  const retry = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (review && !clip && !confirm) retry.current?.focus();
  }, [review, clip, confirm]);
  const [stream, setStream] = useState<MediaStream>();
  async function submit(file: File) {
    setPhase("sending");
    setError("");
    selectVoice();
    try {
      if (await onSend(file)) return;
    } catch {
      /* Keep the same recording for retry. */
    }
    setPhase("review");
    setError("voiceCapture.sendFailed");
  }
  async function record() {
    if (active.current || sending) return;
    selectVoice();
    const session: Session = { controller: new AbortController() };
    active.current = session;
    setPhase("starting");
    setError("");
    try {
      const file = await recordVoiceClip(
        session.controller.signal,
        (stop, mic) => {
          if (active.current !== session) return;
          session.settle = reserveDraft?.();
          session.stop = stop;
          setStream(mic);
          setPhase("recording");
        },
        () => {
          if (active.current === session) setPhase("finishing");
        },
      );
      session.settle?.(file);
      if (active.current !== session) return;
      active.current = null;
      setStream(undefined);
      if (!file) {
        setError("voiceCapture.failed");
        setPhase("review");
        return;
      }
      // Replace a previous take only after a successful recording.
      retain?.(file, clip);
      setClip(file);
      if (session.discard || clip) {
        setPreviousTake(clip);
        setConfirm(true);
      }
      setPhase("review");
    } catch (e) {
      session.settle?.(null);
      if (active.current !== session) return;
      active.current = null;
      setStream(undefined);
      setPhase("review");
      setError(
        e instanceof DOMException && e.name === "NotAllowedError"
          ? "voiceCapture.permission"
          : "voiceCapture.failed",
      );
    }
  }
  useEffect(() => {
    // Mount is authorized only by the composer's microphone action, never preload.
    let mounted = true;
    void Promise.resolve().then(() => {
      if (mounted && !initial) void record();
    });
    return () => {
      mounted = false;
      const session = active.current;
      active.current = null;
      if (session?.settle) session.stop?.();
      else session?.controller.abort();
    };
    // One initial take per explicit opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  function stop() {
    const session = active.current;
    if (!session?.stop) return;
    setPhase("finishing");
    session.stop();
  }
  function abandonTake() {
    active.current?.controller.abort();
    active.current = null;
    setStream(undefined);
    if (clip) setPhase("review");
    else onCancel();
  }
  function cancel() {
    if (sending) return;
    if (phase === "starting") {
      abandonTake();
      return;
    }
    if (live) {
      if (active.current) active.current.discard = true;
      stop();
      return;
    }
    if (clip && !confirm) {
      setConfirm(true);
      return;
    }
    if (confirm && previousTake) {
      retain?.(previousTake, null);
      setClip(previousTake);
      setPreviousTake(null);
      setConfirm(false);
      return;
    }
    active.current?.controller.abort();
    onCancel();
  }
  function keepTake() {
    if (clip) retain?.(clip, null);
    setPreviousTake(null);
    setConfirm(false);
  }
  const action = live
    ? t("voiceCapture.stop")
    : clip
      ? t("voiceCapture.again")
      : t("voiceCapture.record");
  const status = review
    ? clip
      ? t("voiceCapture.preview")
      : ""
    : live
      ? t("voiceCapture.record")
      : sending
        ? t("message.sending")
        : phase === "finishing"
          ? t("voiceCapture.finishing")
          : t("voiceCapture.starting");
  const discard =
    clip && review ? t("voiceCapture.discard") : t("common.cancel");
  return (
    <section
      data-testid="voice-capture-dialog"
      aria-label={t("voiceCapture.title")}
      className="composer-dock [&_button]:max-w-full [&_button]:whitespace-normal [&_button]:[overflow-wrap:anywhere] [&_button]:h-auto [&_button]:min-h-10 max-h-[50vh] shrink-0 overflow-y-auto border-t bg-[hsl(var(--composer-surface))] px-4 py-3"
      onKeyDown={(e) => {
        if (e.key !== "Escape") return;
        e.stopPropagation();
        e.preventDefault();
        if (sending) return;
        if (confirm && previousTake) {
          selectVoice();
          choice.current?.focus();
          return;
        }
        if (confirm) keepTake();
        else if (phase !== "finishing") cancel();
      }}
    >
      <div className="mx-auto max-w-[820px]">
        {error && (
          <p role="alert" className="mb-2 text-sm text-destructive">
            {t(error)}
          </p>
        )}
        <div className="flex flex-wrap items-center gap-2 rounded-xl border bg-background px-2 py-1.5">
          {confirm && previousTake && clip ? (
            <div className="flex w-full flex-wrap items-center gap-3">
              <span
                ref={choice}
                tabIndex={-1}
                role="status"
                className="w-full text-sm"
              >
                {t("voiceCapture.choose")}
              </span>
              <div className="flex flex-wrap items-center gap-1">
                <Take file={previousTake} label={t("voiceCapture.previous")} />
                <Button variant="outline" onClick={cancel}>
                  {t("voiceCapture.previous")}
                </Button>
              </div>
              <div className="flex flex-wrap items-center gap-1">
                <Take file={clip} label={t("voiceCapture.newTake")} />
                <Button variant="outline" onClick={keepTake}>
                  {t("voiceCapture.newTake")}
                </Button>
              </div>
            </div>
          ) : confirm ? (
            <div
              role="group"
              aria-label={t("voiceCapture.confirm")}
              className="flex flex-1 flex-wrap items-center justify-end gap-2"
            >
              <span className="mr-auto text-sm">
                {t("voiceCapture.confirm")}
              </span>
              <Button autoFocus variant="outline" onClick={keepTake}>
                {t("common.cancel")}
              </Button>
              <Button variant="destructive" onClick={cancel}>
                {discard}
              </Button>
            </div>
          ) : (
            <>
              <Button
                variant="ghost"
                size="icon"
                title={discard}
                aria-label={discard}
                disabled={sending || phase === "finishing"}
                onClick={cancel}
              >
                {review && clip ? <Trash2 /> : <X />}
              </Button>
              <span
                role="status"
                className={
                  live || review
                    ? "sr-only"
                    : "min-w-0 flex-1 text-sm text-muted-foreground"
                }
              >
                {status}
              </span>
              {live && <RecordingTime stream={stream!} />}
              {review && (
                <div className="flex min-w-28 flex-1 justify-center">
                  {clip && (
                    <Take focus file={clip} label={t("voiceCapture.preview")} />
                  )}
                </div>
              )}
              <Button
                ref={retry}
                autoFocus={!clip}
                size={live || review ? "sm" : "icon"}
                variant="ghost"
                aria-label={review || live ? action : status}
                title={review || live ? action : status}
                aria-disabled={!live && !review}
                onClick={() => {
                  if (live) stop();
                  else if (review) void record();
                }}
              >
                {live ? (
                  <Square className="text-destructive" fill="currentColor" />
                ) : !review ? (
                  <LoaderCircle className="motion-safe:animate-spin" />
                ) : clip ? (
                  <RotateCcw />
                ) : (
                  <Mic />
                )}
                {(live || review) && action}
              </Button>
              <Button
                size="sm"
                title={t("voiceCapture.send")}
                aria-label={t("voiceCapture.send")}
                disabled={!review || !clip}
                onClick={() => {
                  if (review && clip) void submit(clip);
                }}
              >
                <Send />
                {t("composer.send")}
              </Button>
            </>
          )}
        </div>
      </div>
    </section>
  );
}
