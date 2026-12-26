import { useMotionOK } from "@/lib/motion";
import { AppSelect } from "@/components/ui/app-select";
import { PermissionLink } from "./DevicePermissions";
import {
  speechLocale,
  prepareSpeech,
  type SpeechScope,
} from "./attachments/voiceInput";

import { useLayoutEffect, useEffect, useRef, useState } from "react";
import { useSpeechReadiness } from "./useSpeechReadiness";
import { SpeechOptions, SpeechSetup } from "./SpeechSetup";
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
import {
  captions,
  hasEditedCaption,
  CAPTION_LIMIT,
  captionSize,
  captionFormat,
} from "@/lib/voiceCaption";
import { VOICE_BYTES, VOICE_SECONDS } from "@/lib/voiceMessage";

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
    return () => clearInterval(timer);
  }, []);
  const motionOK = useMotionOK();
  useEffect(() => {
    if (!motionOK) return;
    let context: AudioContext | undefined;
    let sample: ReturnType<typeof setInterval> | undefined;
    function release() {
      clearInterval(sample);
      void context?.close().catch(() => {});
      context = undefined;
    }
    function updateMeter() {
      if (document.visibilityState === "hidden") return release();
      const node = canvas.current;
      if (!node || !stream || context) return;
      try {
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
      } catch {
        release();
      }
    }
    updateMeter();
    document.addEventListener("visibilitychange", updateMeter);
    return () => {
      document.removeEventListener("visibilitychange", updateMeter);
      release();
    };
  }, [stream, motionOK]);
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
  explicitTranscript?: boolean;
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
    auto?: boolean;
    edited?: () => boolean;
    release?: AbortSignal;
    blocked?: boolean;
    setConfirming?: (confirming: boolean) => void;
    restored?: boolean;
    reviewTake?: (file: File | null) => boolean;
    snapshot?: () => void;
    captureOrigin?: () => () => boolean;
    onText: (file: File, words: string) => boolean;
  };
  initial?: import("./attachments/useAttachmentIntake").VoiceTake;
  reserveDraft?: () => ((file: File | null) => void) | undefined;
  retain?: (clip: File, previous: File | null) => void;
  claimOpening?: () => boolean;
  onCancel: () => void;
  onSend: (file: File, caption?: string) => Promise<boolean>;
}) {
  const { t } = useTranslation();
  const active = useRef<Session | null>(null);
  const [language, setLanguage] = useState(speech?.language || "system");
  const readiness = useSpeechReadiness(!!speech, language);
  const [requested, setRequested] = useState(
    speech?.auto ?? !!speech?.language,
  );
  const [askInsert, setAskInsert] = useState(false);
  // The encoder completion belongs to the original record() call. Read the
  // latest per-take choice without restarting the microphone or caching PCM.
  const replayLanguage = useRef<{ selection: string; locale: string } | null>(
    null,
  );
  const recovery = useRef<{
    file: File;
    locale: string;
    current?: () => boolean;
  } | null>(null);
  function rememberFailure(file: File, locale: string) {
    recovery.current = {
      file,
      locale,
      current: latestSpeech.current?.captureOrigin?.(),
    };
  }
  function changeTake(enabled: boolean, locale: string) {
    recovery.current = null;
    setRequested(enabled);
    setLanguage(locale);
    setSpeechIssue("");
    if (!live) return;
    const session = active.current;
    if (!session || session.stopped) return;
    session.explicitTranscript =
      enabled && (!requested || session.explicitTranscript);
    session.recognizer?.cancel();
    session.recognizer = undefined;
    setPartial("");
    replayLanguage.current = enabled
      ? { selection: locale, locale: speechLocale(locale) }
      : null;
  }
  const [partial, setPartial] = useState("");
  const [inline, setInline] = useState(!!speech?.restored);
  const [recognizing, setRecognizing] = useState(false);

  const latestSpeech = useRef(speech);
  useLayoutEffect(() => {
    latestSpeech.current = speech;
  });
  const [phase, setPhase] = useState<
    "starting" | "recording" | "finishing" | "review" | "sending"
  >(initial ? "review" : "starting");
  const [clip, setClip] = useState<File | null>(initial?.clip ?? null);
  const [, renderCaption] = useState(0);
  const caption = clip ? captions.get(clip) : undefined;
  const attached = !!caption?.attached;
  const tooLarge = !!(
    clip &&
    attached &&
    caption &&
    (caption.text.length > CAPTION_LIMIT ||
      captionSize(clip, caption.text) > VOICE_BYTES)
  );
  function editCaption(text: string, enabled: boolean, edited: boolean) {
    if (!clip) return;
    captions.set(clip, { text, attached: enabled, edited });
    renderCaption((n) => n + 1);
  }
  const [speechIssue, setSpeechIssue] = useState("");
  const [error, setError] = useState("");
  const [previousTake, setPreviousTake] = useState<File | null>(
    initial?.previous ?? null,
  );
  const [confirm, setConfirm] = useState(!!initial?.previous);
  const setConfirming = speech?.setConfirming;
  useLayoutEffect(() => {
    setConfirming?.((confirm || askInsert || recognizing) && inline);
  }, [confirm, askInsert, recognizing, inline, setConfirming]);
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
  const wasAsking = useRef(false);
  useLayoutEffect(() => {
    if (wasAsking.current && !askInsert && !recognizing)
      transcribe.current?.focus();
    wasAsking.current = askInsert;
  }, [askInsert, recognizing]);
  const focusStop = useRef(false);
  const cancelledAtStop = useRef(false);
  const wasRecognizing = useRef(false);
  useLayoutEffect(() => {
    if (recognizing && focusStop.current && focusOnBackground())
      remove.current?.focus({ preventScroll: true });
    focusStop.current = false;
    if (
      wasRecognizing.current &&
      !recognizing &&
      (!inline || cancelledAtStop.current) &&
      focusOnBackground()
    )
      (transcribe.current && !transcribe.current.disabled
        ? transcribe.current
        : remove.current
      )?.focus();
    cancelledAtStop.current = false;
    wasRecognizing.current = recognizing;
  }, [recognizing, inline]);
  const previewArea = useRef<HTMLDivElement>(null);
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
    recovery.current = null;
    active.current?.controller.abort();
    active.current = null;
    setRecognizing(false);
    setPhase("sending");
    setError("");
    selectVoice();
    try {
      if (
        attached && caption
          ? await onSend(file, caption.text.trim())
          : await onSend(file)
      )
        return;
    } catch {
      /* Keep the same recording for retry. */
    }
    setPhase("review");
    setError("voiceCapture.sendFailed");
  }
  function speechError(error: unknown, retained: boolean) {
    if (error instanceof Error && error.message === "!setup")
      return "voiceCapture.setup";
    if (error instanceof Error && error.message === "!busy")
      return "voiceCapture.busy";
    if (error instanceof Error && error.message === "!unsupported")
      return "voiceCapture.unsupported";
    if (error instanceof Error && error.message === "!permission")
      return "voiceCapture.speechPermission";
    return retained ? "voiceCapture.unavailable" : "voiceCapture.startFailed";
  }
  async function completeSpeech(session: Session, file: File, replay?: string) {
    const locale = replay && speechLocale(replay);
    setRecognizing(true);
    try {
      if (locale && speech) {
        session.recognizer = await prepareSpeech(
          speech.scope,
          locale,
          session.controller.signal,
          (words) => {
            if (active.current === session) setPartial(words);
          },
        );
        await session.recognizer.replay(file);
      }
      const words = await session.recognizer?.finish();
      if (active.current !== session) return;
      const previousCaption = captions.get(file);
      if (words && !previousCaption?.edited)
        captions.set(file, {
          text: words,
          attached: previousCaption?.text === words && previousCaption.attached,
          edited: false,
        });
      if (words && latestSpeech.current?.onText(file, words)) setInline(true);
      else setSpeechIssue("voiceCapture.unavailable");
    } catch (error) {
      if (active.current === session) {
        if (session.explicitTranscript && locale) rememberFailure(file, locale);
        setSpeechIssue(speechError(error, true));
      }
    } finally {
      session.recognizer?.cancel();
      if (active.current === session) {
        active.current = null;
        setRecognizing(false);
        setPartial("");
      }
    }
  }
  function retrySpeech(file: File, resume = false) {
    if (active.current || sending || speech?.blocked) return;
    const session = {
      controller: new AbortController(),
      explicitTranscript: true,
    };
    recovery.current = null;
    active.current = session;
    setError("");
    setSpeechIssue("");
    setPartial("");
    // Recovery must preserve the selection and revision of the failed request.
    if (!resume) speech?.snapshot?.();
    void completeSpeech(session, file, language);
  }
  function requestTranscript() {
    if (!clip || !speech || speech.blocked || active.current) return;
    if (inline && speech.edited?.()) setAskInsert(true);
    else {
      focusStop.current = document.activeElement === transcribe.current;
      retrySpeech(clip);
    }
  }
  async function record(initialGesture = false) {
    if (active.current || sending) return;
    selectVoice();
    if (clip) reviewTake(null);
    const session: Session = {
      controller: new AbortController(),
      held: initialGesture && !!speech?.release,
    };
    recovery.current = null;
    active.current = session;
    setPhase("starting");
    setError("");
    setSpeechIssue("");
    setPartial("");
    replayLanguage.current = null;
    if (speech && requested && !clip) {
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
        if (active.current === session) {
          setRequested(false);
          setSpeechIssue(speechError(e, false));
        }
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
      const deferred = replayLanguage.current as {
        selection: string;
        locale: string;
      } | null;
      if (deferred && !clip && !session.discard) {
        if (deferred.locale !== speechLocale(deferred.selection)) {
          session.recognizer?.cancel();
          active.current = null;
          setSpeechIssue("voiceCapture.languageChanged");
        } else await completeSpeech(session, file, deferred.locale);
      } else if (session.recognizer && !session.discard) {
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
        e instanceof DOMException &&
          (e.name === "NotAllowedError" || e.name === "SecurityError")
          ? "voiceCapture.permission"
          : "voiceCapture.failed",
      );
    }
  }
  useEffect(() => {
    // Mount is authorized only by the composer's microphone action, never preload.
    let mounted = true;

    const release = () => {
      if (!active.current?.held || active.current.stopped) return;
      if (active.current.stop) stop();
      else abandonTake();
    };
    speech?.release?.addEventListener("abort", release, { once: true });
    void Promise.resolve().then(() => {
      if (!mounted || (claimOpening && !claimOpening())) return;

      if (!initial) {
        if (speech?.release?.aborted) onCancel();
        else void record(true);
      }
    });
    return () => {
      mounted = false;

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
      cancelledAtStop.current = document.activeElement === remove.current;
      recovery.current = null;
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
    setRequested(speech?.auto ?? !!speech?.language);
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
  const discardEdits = review && !!clip && hasEditedCaption(clip);
  const discard = recognizing
    ? t("voiceCapture.stopSpeech")
    : discardEdits
      ? t("voiceCapture.discardBoth")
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
        if (e.nativeEvent.isComposing || e.nativeEvent.keyCode === 229) {
          e.stopPropagation();
          return;
        }
        e.stopPropagation();
        e.preventDefault();
        if (sending) return;
        if (askInsert) {
          setAskInsert(false);
          return;
        }
        if (inline && !confirm && !recognizing) {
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
        {speech &&
          !confirm &&
          !askInsert &&
          !recognizing &&
          (review || live || (phase === "starting" && speechIssue)) && (
            <SpeechSetup
              key={JSON.stringify([
                speech.scope.owner,
                speech.scope.account,
                language,
                phase,
                speechIssue,
                error,
              ])}
              readiness={readiness}
              language={language}
              live={!review}
              issue={error === "voiceCapture.permission" ? error : speechIssue}
              onReady={() => {
                if (error === "voiceCapture.permission") {
                  setError("");
                  const focused = document.activeElement;
                  if (
                    focused === document.body ||
                    focused?.closest("[data-speech-setup]")
                  )
                    (clip
                      ? previewArea.current?.querySelector("button")
                      : retry.current
                    )?.focus();
                  return;
                }
                const setupFocused =
                  document.activeElement === document.body ||
                  !!document.activeElement?.closest("[data-speech-setup]");
                const pending = recovery.current;
                recovery.current = null;
                if (
                  !pending ||
                  pending.file !== clip ||
                  pending.locale !== speechLocale(language) ||
                  pending.current?.() === false ||
                  speech.blocked
                ) {
                  if (setupFocused)
                    (transcribe.current && !transcribe.current.disabled
                      ? transcribe.current
                      : retry.current
                    )?.focus({ preventScroll: true });
                  return;
                }
                focusStop.current = setupFocused;
                setSpeechIssue("");
                if (review && clip && !speech.blocked) {
                  if (inline && speech.edited?.()) setAskInsert(true);
                  else retrySpeech(clip, true);
                }
              }}
            />
          )}
        {!speech && error === "voiceCapture.permission" && (
          <PermissionLink target="microphone" />
        )}
        {(!speech || error !== "voiceCapture.permission") && error && (
          <p role="alert" className="mb-2 text-sm text-destructive">
            {t(error)}
          </p>
        )}
        {speech &&
          !confirm &&
          !askInsert &&
          !recognizing &&
          ((live && !clip) || (review && clip)) && (
            <div className="mb-2 flex flex-wrap items-center gap-2 text-sm">
              {live ? (
                <Button
                  size="sm"
                  variant={requested ? "secondary" : "outline"}
                  aria-pressed={requested}
                  onClick={() => changeTake(!requested, language)}
                >
                  {requested
                    ? t("voiceCapture.stopSpeech")
                    : t("voiceCapture.once")}
                </Button>
              ) : (
                <Button
                  size="sm"
                  variant="outline"
                  ref={transcribe}
                  disabled={speech.blocked}
                  onClick={requestTranscript}
                >
                  {t(inline ? "voiceCapture.redo" : "voiceCapture.transcribe")}
                </Button>
              )}
              <AppSelect
                aria-label={t("voiceCapture.language")}
                className="max-w-full rounded-md border bg-background px-2 py-1.5"
                value={language}
                onChange={(e) => changeTake(requested, e.target.value)}
              >
                <SpeechOptions report={readiness.report} />
              </AppSelect>
              {live && requested && replayLanguage.current && (
                <span role="status">{t("voiceCapture.afterStop")}</span>
              )}
              {!inline && !requested && (
                <small className="text-muted-foreground">
                  {t("voiceCapture.notice")}
                </small>
              )}
            </div>
          )}
        {review &&
          clip &&
          captionFormat(clip.name) &&
          !recognizing &&
          !confirm &&
          !askInsert && (
            <div className="mb-2 space-y-2 text-sm">
              <label className="inline-flex cursor-pointer items-center gap-2">
                <input
                  type="checkbox"
                  className="size-4 accent-primary"
                  checked={attached}
                  onChange={(e) =>
                    editCaption(
                      caption?.text ?? "",
                      e.target.checked,
                      caption?.edited ?? false,
                    )
                  }
                />
                {t("voiceCapture.attachText")}
              </label>
              {!attached && discardEdits && (
                <p role="status">{t("voiceCapture.omitEdit")}</p>
              )}
              {attached && (
                <>
                  <textarea
                    aria-label={t("voiceCapture.attachText")}
                    placeholder={t("voiceCapture.captionHint")}
                    rows={2}
                    className="block max-h-36 min-h-16 w-full rounded-lg border bg-background px-3 py-2"
                    value={caption?.text ?? ""}
                    maxLength={CAPTION_LIMIT}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") e.stopPropagation();
                    }}
                    onChange={(e) =>
                      editCaption(
                        e.target.value.split("\0").join(""),
                        true,
                        true,
                      )
                    }
                  />
                  {tooLarge && (
                    <p role="alert" className="text-destructive">
                      {t("voiceCapture.captionLimit")}
                    </p>
                  )}
                </>
              )}
            </div>
          )}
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
        <div className="flex flex-wrap items-center gap-2 rounded-xl border bg-background px-2 py-1.5">
          {askInsert && clip ? (
            <>
              <span className="flex-1 text-sm">{t("voiceCapture.edited")}</span>
              <Button
                autoFocus
                variant="outline"
                onClick={() => setAskInsert(false)}
              >
                {t("common.cancel")}
              </Button>
              <Button
                disabled={speech?.blocked}
                onClick={() => {
                  focusStop.current = true;
                  setAskInsert(false);
                  retrySpeech(clip);
                }}
              >
                {t("voiceCapture.insert")}
              </Button>
            </>
          ) : confirm && previousTake && clip ? (
            <div className="flex w-full flex-wrap items-center gap-3">
              <span
                ref={choice}
                tabIndex={-1}
                role="status"
                className="w-full text-sm"
              >
                {/* Always warns that the other recording will be removed, including audio-only review. */}
                {t("voiceCapture.choose")}{" "}
                {speech && t("voiceCapture.replaceText")}{" "}
                {speech && t("voiceCapture.retakeHint")}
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
                <TakeText
                  label={t("voiceCapture.previousAudio")}
                  file={previousTake}
                />
              </div>
              <div className="flex flex-wrap items-center gap-1">
                <span className="text-sm">{t("voiceCapture.newAudio")}</span>
                <Take file={clip} label={t("voiceCapture.newAudio")} />
                <Button variant="outline" onClick={keepTake}>
                  {t("voiceCapture.newTake")}
                </Button>
                <TakeText label={t("voiceCapture.newAudio")} file={clip} />
              </div>
            </div>
          ) : confirm ? (
            <div
              role="group"
              aria-label={t("voiceCapture.confirm")}
              className="flex flex-1 flex-wrap items-center justify-end gap-2"
            >
              <span className="mr-auto text-sm">
                {discardEdits
                  ? t("voiceCapture.discardBoth")
                  : t("voiceCapture.confirm")}
              </span>
              {discardEdits && clip && (
                <TakeText label={t("voiceCapture.newAudio")} file={clip} />
              )}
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
                <div
                  ref={previewArea}
                  className="flex min-w-28 flex-1 justify-center"
                >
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
                  review && clip && speech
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
                ref={sendAudio}
                variant={inline && !attached ? "outline" : "default"}
                title={t(
                  attached
                    ? "voiceCapture.sendBoth"
                    : inline
                      ? "voiceCapture.original"
                      : "voiceCapture.send",
                )}
                aria-label={t(
                  attached
                    ? "voiceCapture.sendBoth"
                    : inline
                      ? "voiceCapture.original"
                      : "voiceCapture.send",
                )}
                disabled={
                  !review ||
                  !clip ||
                  recognizing ||
                  speech?.blocked ||
                  tooLarge ||
                  (attached && !caption?.text.trim())
                }
                onClick={() => {
                  if (review && clip) void submit(clip);
                }}
              >
                <Send />
                {t(
                  attached
                    ? "voiceCapture.sendBoth"
                    : inline
                      ? "voiceCapture.original"
                      : "composer.send",
                )}
              </Button>
            </>
          )}
        </div>
      </div>
    </section>
  );
}

function TakeText({ file, label }: { file: File; label: string }) {
  const caption = captions.get(file);
  if (!caption?.text.trim() || (!caption.attached && !caption.edited))
    return null;
  return (
    <p
      dir="auto"
      tabIndex={0}
      role="group"
      aria-label={label}
      className="basis-full max-h-24 overflow-auto whitespace-pre-wrap [overflow-wrap:anywhere] text-sm"
    >
      {caption.text}
    </p>
  );
}
