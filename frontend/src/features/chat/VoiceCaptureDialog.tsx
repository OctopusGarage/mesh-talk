import { prepareSpeech, type SpeechScope } from "./attachments/voiceInput";
import { settings as settingsApi } from "@/lib/api";
import { useSettings } from "@/store/settings";
import { useLayoutEffect, useEffect, useRef, useState } from "react";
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
  recognizer?: Awaited<ReturnType<typeof prepareSpeech>>;
  stop?: () => void;
  held?: boolean;
  stopped?: boolean;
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
        previewLabel={label}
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
  claimOpening,
  onSend,
  initial,
  reserveDraft,
  retain,
  speech,
}: {
  speech?: {
    scope: SpeechScope;
    language?: string | null;
    release?: AbortSignal;
    blocked?: boolean;
    setConfirming?: (confirming: boolean) => void;
    restored?: boolean;
    reviewTake?: (file: File | null) => boolean;
    snapshot?: () => void;
    onText: (file: File, words: string) => boolean;
  };
  initial?: import("./attachments/useAttachmentIntake").VoiceTake;
  reserveDraft?: () => ((file: File | null) => void) | undefined;
  retain?: (clip: File, previous: File | null) => void;
  claimOpening?: () => boolean;
  onCancel: () => void;
  onSend: (file: File) => Promise<boolean>;
}) {
  const { t } = useTranslation();
  const active = useRef<Session | null>(null);
  const [setup, setSetup] = useState(
    !!speech && speech.language == null && !initial,
  );
  const [waitingForRelease, setWaitingForRelease] = useState(
    !!speech?.release && !speech.release.aborted,
  );
  const [saving, setSaving] = useState(false);
  const [partial, setPartial] = useState("");
  const [inline, setInline] = useState(!!speech?.restored);
  const [recognizing, setRecognizing] = useState(false);
  const alive = useRef(false);
  const latestSpeech = useRef(speech);
  useLayoutEffect(() => {
    latestSpeech.current = speech;
  });
  async function choose(language: string) {
    setSaving(true);
    try {
      if (language || !error) {
        await settingsApi.update({ speech_language: language });
        if (!alive.current) return;
        void useSettings.getState().load();
      }
      // Setup consumes the hold. A separate explicit click starts a normal take.
      setSetup(false);
      void record(language);
    } catch {
      if (alive.current) {
        setSaving(false);
        setError("voiceCapture.saveFailed");
      }
    }
  }

  const [phase, setPhase] = useState<
    "starting" | "recording" | "finishing" | "review" | "sending"
  >(initial ? "review" : "starting");
  const [clip, setClip] = useState<File | null>(initial?.clip ?? null);
  const [speechIssue, setSpeechIssue] = useState("");
  const [error, setError] = useState("");
  const [previousTake, setPreviousTake] = useState<File | null>(
    initial?.previous ?? null,
  );
  const [confirm, setConfirm] = useState(!!initial?.previous);
  const setConfirming = speech?.setConfirming;
  useLayoutEffect(() => {
    setConfirming?.(confirm && inline);
  }, [confirm, inline, setConfirming]);
  // Only explicit Send can submit. Stop and the 60-second limit always enter review.
  const live = phase === "recording";
  const sending = phase === "sending";
  const review = phase === "review";
  const choice = useRef<HTMLSpanElement>(null);
  useEffect(() => {
    if (confirm && previousTake) choice.current?.focus();
  }, [confirm, previousTake]);
  const remove = useRef<HTMLButtonElement>(null);
  const returnToRemove = useRef(false);
  useLayoutEffect(() => {
    if (!confirm && returnToRemove.current) {
      returnToRemove.current = false;
      remove.current?.focus();
    }
  }, [confirm, review, inline]);
  function focusOnBackground() {
    const focused = document.activeElement;
    return (
      focused === document.body ||
      (focused instanceof HTMLElement &&
        focused.tabIndex < 0 &&
        focused.contains(remove.current))
    );
  }
  const transcribe = useRef<HTMLButtonElement>(null);
  const wasRecognizing = useRef(false);
  useLayoutEffect(() => {
    if (
      wasRecognizing.current &&
      !recognizing &&
      !inline &&
      focusOnBackground()
    )
      (transcribe.current && !transcribe.current.disabled
        ? transcribe.current
        : remove.current
      )?.focus();
    wasRecognizing.current = recognizing;
  }, [recognizing, inline]);
  const retry = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (review && !clip && !confirm) retry.current?.focus();
  }, [review, clip, confirm]);
  const [stream, setStream] = useState<MediaStream>();
  const followSpeech = useRef(true);
  const wordsEnd = useRef<HTMLParagraphElement>(null);
  useLayoutEffect(() => {
    const el = wordsEnd.current;
    if (!el) followSpeech.current = true;
    else if (followSpeech.current) el.scrollTop = el.scrollHeight;
  }, [partial]);
  const sendAudio = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => {
    if (review && error === "voiceCapture.sendFailed" && focusOnBackground())
      sendAudio.current?.focus({ preventScroll: true });
  }, [review, error]);
  async function submit(file: File) {
    active.current?.controller.abort();
    active.current = null;
    setRecognizing(false);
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
  function speechError(error: unknown, retained: boolean) {
    if (error instanceof Error && error.message === "!unsupported")
      return "voiceCapture.unsupported";
    if (error instanceof Error && error.message === "!permission")
      return "voiceCapture.speechPermission";
    return retained ? "voiceCapture.unavailable" : "voiceCapture.startFailed";
  }
  async function completeSpeech(session: Session, file: File, replay = false) {
    setRecognizing(true);
    try {
      if (replay && speech?.language) {
        session.recognizer = await prepareSpeech(
          speech.scope,
          speech.language,
          session.controller.signal,
          (words) => {
            if (active.current === session) setPartial(words);
          },
        );
        await session.recognizer.replay(file);
      }
      const words = await session.recognizer?.finish();
      if (active.current !== session) return;
      if (words && latestSpeech.current?.onText(file, words)) setInline(true);
      else setSpeechIssue("voiceCapture.unavailable");
    } catch (error) {
      if (active.current === session) setSpeechIssue(speechError(error, true));
    } finally {
      session.recognizer?.cancel();
      if (active.current === session) {
        active.current = null;
        setRecognizing(false);
        setPartial("");
      }
    }
  }
  function retrySpeech(file: File) {
    if (active.current || sending || speech?.blocked) return;
    const session = { controller: new AbortController() };
    active.current = session;
    setError("");
    setSpeechIssue("");
    setPartial("");
    speech?.snapshot?.();
    void completeSpeech(session, file, true);
  }
  async function record(language = speech?.language, initialGesture = false) {
    if (active.current || sending) return;
    selectVoice();
    if (clip) reviewTake(null);
    const session: Session = {
      controller: new AbortController(),
      held: initialGesture && !!speech?.release,
    };
    active.current = session;
    setPhase("starting");
    setError("");
    setSpeechIssue("");
    setPartial("");
    if (speech && language && !clip) {
      try {
        session.recognizer = await prepareSpeech(
          speech.scope,
          language,
          session.controller.signal,
          (words) => {
            if (active.current === session) setPartial(words);
          },
        );
      } catch (e) {
        if (active.current === session) setSpeechIssue(speechError(e, false));
      }
      if (active.current !== session) return;
    }
    try {
      const file = await recordVoiceClip(
        session.controller.signal,
        (stop, mic) => {
          if (active.current !== session) return;
          session.settle = reserveDraft?.();
          session.stop = stop;
          session.recognizer?.listen(mic);
          setStream(mic);
          setPhase("recording");
        },
        () => {
          session.stopped = true;
          session.recognizer?.disconnect();
          if (active.current === session) setPhase("finishing");
        },
      );
      session.stopped = true;
      session.settle?.(file);
      if (active.current !== session) return;
      setStream(undefined);
      if (!file) {
        session.recognizer?.cancel();
        active.current = null;
        if (clip) reviewTake(clip);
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
      if (session.recognizer && !session.discard) {
        await completeSpeech(session, file);
      } else {
        session.recognizer?.cancel();
        active.current = null;
      }
    } catch (e) {
      session.recognizer?.cancel();
      session.settle?.(null);
      if (active.current !== session) return;
      active.current = null;
      setStream(undefined);
      if (clip) reviewTake(clip);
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
    alive.current = true;
    const release = () => {
      if (setup) setWaitingForRelease(false);
      if (!active.current?.held || active.current.stopped) return;
      if (active.current.stop) stop();
      else abandonTake();
    };
    speech?.release?.addEventListener("abort", release, { once: true });
    void Promise.resolve().then(() => {
      if (!mounted || (claimOpening && !claimOpening())) return;
      if (setup && speech?.release?.aborted) setWaitingForRelease(false);
      if (!initial && !setup) {
        if (speech?.release?.aborted) onCancel();
        else void record(speech?.language, true);
      }
    });
    return () => {
      mounted = false;
      alive.current = false;
      speech?.release?.removeEventListener("abort", release);
      const session = active.current;
      active.current = null;
      session?.recognizer?.cancel();
      if (session?.settle) {
        // Keep the reserved encoder alive until its final data arrives.
        if (!session.stopped) session.stop?.();
      } else session?.controller.abort();
    };
    // One initial take per explicit opening.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  function stop() {
    const session = active.current;
    if (!session?.stop || session.stopped) return;
    session.stopped = true;
    setPhase("finishing");
    session.stop();
  }
  function reviewTake(file: File | null) {
    const linked = !!latestSpeech.current?.reviewTake?.(file);
    if (linked) returnToRemove.current = true;
    setInline(linked);
  }
  function abandonTake() {
    active.current?.controller.abort();
    active.current = null;
    setStream(undefined);
    if (clip) {
      reviewTake(clip);
      setPhase("review");
    } else onCancel();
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
    if (recognizing) {
      setPartial("");
      active.current?.controller.abort();
      active.current = null;
      setRecognizing(false);
      return;
    }
    if (clip && !confirm) {
      setConfirm(true);
      return;
    }
    if (confirm && previousTake) {
      retain?.(previousTake, null);
      reviewTake(previousTake);
      setClip(previousTake);
      setPreviousTake(null);
      setConfirm(false);
      return;
    }
    active.current?.controller.abort();
    onCancel();
  }
  function keepTake() {
    returnToRemove.current = inline && !previousTake;
    if (previousTake) reviewTake(clip);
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
  const discard = recognizing
    ? t("voiceCapture.stopSpeech")
    : inline
      ? t("voiceCapture.remove")
      : clip && review
        ? t("voiceCapture.discard")
        : t("common.cancel");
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
        if (inline && !confirm) {
          selectVoice();
          return;
        }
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
        {speechIssue && (
          <p role="alert" className="mb-2 text-sm text-destructive">
            {t(speechIssue)}
          </p>
        )}
        {error && (
          <p role="alert" className="mb-2 text-sm text-destructive">
            {t(error)}
          </p>
        )}
        {setup ? (
          <div className="flex flex-wrap items-center justify-end gap-2">
            <p className="w-full text-sm">{t("voiceCapture.notice")}</p>
            {speech?.release && (
              <p role="status" className="w-full text-sm">
                {t("voiceCapture.firstHold")}
              </p>
            )}
            <Button autoFocus variant="ghost" onClick={onCancel}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="outline"
              disabled={saving || waitingForRelease}
              onClick={() => void choose("")}
            >
              {t("voiceCapture.only")}
            </Button>
            <Button
              disabled={saving || waitingForRelease}
              onClick={() => void choose("system")}
            >
              {t("voiceCapture.input")}
            </Button>
          </div>
        ) : (
          <>
            {(live || recognizing) && partial && (
              <p
                ref={wordsEnd}
                tabIndex={0}
                onScroll={({ currentTarget: el }) => {
                  followSpeech.current =
                    el.scrollHeight - el.clientHeight - el.scrollTop <= 8;
                }}
                className="mb-2 max-h-24 overflow-auto whitespace-pre-wrap break-words text-muted-foreground"
              >
                {partial}
              </p>
            )}
            {recognizing && (
              <p role="status" className="text-xs text-muted-foreground">
                {t("voiceCapture.transcribing")}
              </p>
            )}
            {review && speech?.blocked && (
              <p role="status">{t("voiceCapture.blocked")}</p>
            )}
            {review &&
              !inline &&
              clip &&
              !confirm &&
              !recognizing &&
              speech?.language && (
                <Button
                  size="sm"
                  variant="ghost"
                  ref={transcribe}
                  disabled={speech.blocked}
                  onClick={() => retrySpeech(clip)}
                >
                  {t("voiceCapture.transcribe")}
                </Button>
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
                    {t("voiceCapture.choose")}{" "}
                    {speech && t("voiceCapture.replaceText")}{" "}
                    {speech?.language && t("voiceCapture.retakeHint")}
                  </span>
                  <div className="flex flex-wrap items-center gap-1">
                    <span className="text-sm">
                      {t("voiceCapture.previousAudio")}
                    </span>
                    <Take
                      file={previousTake}
                      label={t("voiceCapture.previousAudio")}
                    />
                    <Button variant="outline" onClick={cancel}>
                      {t("voiceCapture.previous")}
                    </Button>
                  </div>
                  <div className="flex flex-wrap items-center gap-1">
                    <span className="text-sm">
                      {t("voiceCapture.newAudio")}
                    </span>
                    <Take file={clip} label={t("voiceCapture.newAudio")} />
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
                    size={recognizing ? "sm" : "icon"}
                    key={recognizing ? "stop-speech" : "remove-take"}
                    ref={remove}
                    title={discard}
                    aria-label={discard}
                    disabled={sending || phase === "finishing"}
                    onClick={cancel}
                  >
                    {recognizing ? (
                      discard
                    ) : review && clip && !inline ? (
                      <Trash2 />
                    ) : (
                      <X />
                    )}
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
                        <Take
                          focus={!inline && !recognizing}
                          file={clip}
                          label={t("voiceCapture.preview")}
                        />
                      )}
                    </div>
                  )}
                  <Button
                    disabled={recognizing || (review && speech?.blocked)}
                    data-voice-record=""
                    ref={retry}
                    autoFocus={!clip}
                    size={live || review ? "sm" : "icon"}
                    variant="ghost"
                    aria-label={review || live ? action : status}
                    title={
                      review && clip && speech?.language
                        ? action + " · " + t("voiceCapture.retakeHint")
                        : review || live
                          ? action
                          : status
                    }
                    aria-disabled={!live && !review}
                    onClick={() => {
                      if (live) stop();
                      else if (review) void record();
                    }}
                  >
                    {live ? (
                      <Square
                        className="text-destructive"
                        fill="currentColor"
                      />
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
                    ref={sendAudio}
                    variant={inline ? "outline" : "default"}
                    title={t(
                      inline ? "voiceCapture.original" : "voiceCapture.send",
                    )}
                    aria-label={t(
                      inline ? "voiceCapture.original" : "voiceCapture.send",
                    )}
                    disabled={
                      !review || !clip || recognizing || speech?.blocked
                    }
                    onClick={() => {
                      if (review && clip) void submit(clip);
                    }}
                  >
                    <Send />
                    {t(inline ? "voiceCapture.original" : "composer.send")}
                  </Button>
                </>
              )}
            </div>
          </>
        )}
      </div>
    </section>
  );
}
