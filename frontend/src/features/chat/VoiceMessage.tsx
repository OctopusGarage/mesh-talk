import { mayHaveCaption, readVoiceCaption } from "@/lib/voiceCaption";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  CircleAlert,
  LoaderCircle,
  Pause,
  Play,
  RotateCcw,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { useFileObjectUrl } from "./mediaFile";

import { selectVoice } from "./voicePlayback";
import { useAuth } from "@/store/auth";

// Disposable per-login indicator, never a receipt or cross-device read state.
const heard = new Set<string>();

export function VoiceMessage({
  size = 0,
  previewLabel,
  focusPreview = false,
  incoming = false,
  previewUrl,
  fileConv,
  seconds,
  mime,
  onRight,
  waiting,
  unavailable,
}: {
  size?: number;
  previewLabel?: string;
  focusPreview?: boolean;
  incoming?: boolean;
  previewUrl?: string;
  fileConv: string;
  seconds: number;
  mime: string;
  onRight: boolean;
  waiting: boolean;
  unavailable: boolean;
}) {
  const { t } = useTranslation();
  const audio = useRef<HTMLAudioElement>(null);
  const [state, setState] = useState<
    "idle" | "loading" | "buffering" | "playing" | "paused" | "error"
  >("idle");
  const [elapsed, setElapsed] = useState(0);
  const generation = useAuth((s) => s.generation);
  const heardKey = generation + ":" + fileConv;
  const primary = useRef<HTMLButtonElement>(null);
  const speedControl = useCallback((node: HTMLButtonElement | null) => {
    if (!node) return;
    return () => {
      if (document.activeElement === node)
        primary.current?.focus({ preventScroll: true });
    };
  }, []);
  const requested = useRef(false);
  const [listenedKey, setListenedKey] = useState("");
  const [speed, setSpeed] = useState(1);
  const selected = state !== "idle" && state !== "error";
  const blocked = waiting || unavailable;
  const candidate = !previewUrl && !blocked && mayHaveCaption(size, mime);
  const [visible, setVisible] = useState(false);
  const [caption, setCaption] = useState<{
    key: string;
    text: string;
    failed?: boolean;
  }>();
  useEffect(() => {
    const node = primary.current;
    if (!candidate || !node) return;
    if (typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver(([entry]) =>
      setVisible(entry.isIntersecting),
    );
    observer.observe(node);
    return () => observer.disconnect();
  }, [candidate, heardKey]);
  const cachedText = caption?.key === heardKey ? caption.text : undefined;
  const source = useFileObjectUrl(
    fileConv,
    !previewUrl &&
      (selected || (candidate && visible && cachedText === undefined)) &&
      !blocked,
    mime,
    {
      onReadError: () => {
        if (selected) fail();
        else setCaption({ key: heardKey, text: "", failed: true });
      },
      onBytes: candidate
        ? (bytes) =>
            setCaption({ key: heardKey, text: readVoiceCaption(bytes, mime) })
        : undefined,
    },
  );
  const url = selected && !blocked ? previewUrl || source : null;
  const release = useRef<() => void>(undefined);
  function fail() {
    release.current?.();
    requested.current = false;
    setElapsed(0);
    setState("error");
  }
  useEffect(() => () => release.current?.(), []);
  useEffect(() => {
    if (blocked && selected) {
      requested.current = false;
      setElapsed(0);
      setState("idle");
      release.current?.();
    }
  }, [blocked, selected]);
  useEffect(() => {
    const player = audio.current;
    if (!player || !url) return;
    // Replacing a URL must not resume a paused message.
    if (!requested.current) {
      setElapsed(0);
      setState("paused");
      return () => player.pause();
    }
    let live = true;
    void player.play().catch(() => {
      if (live && requested.current) fail();
    });
    return () => {
      live = false;
      player.pause();
    };
  }, [url]);
  const buffering = state === "buffering";
  const playing = state === "playing" || buffering;
  const loading = waiting || state === "loading";
  const failed = state === "error";
  const remaining = Math.max(0, seconds - Math.floor(elapsed));
  const label = unavailable
    ? t("recovery.mediaUnavailable")
    : waiting
      ? t("common.loading")
      : loading
        ? t("common.cancel")
        : failed
          ? t("voiceCapture.playFailed") + " · " + t("common.retry")
          : t(playing ? "voiceCapture.pause" : "voiceCapture.play");
  const showLoading = buffering || (loading && !blocked);
  const unheard =
    incoming && listenedKey !== heardKey && !heard.has(heardKey) && !blocked;
  function toggle() {
    if (blocked) return;
    if (loading) {
      requested.current = false;
      release.current?.();
      audio.current?.pause();
      setState("idle");
      setElapsed(0);
      return;
    }
    if (playing) {
      requested.current = false;
      setState("paused");
      audio.current?.pause();
      return;
    }
    if (state === "paused" && audio.current) {
      requested.current = true;
      setState("loading");
      const player = audio.current;
      void player.play().catch(() => {
        if (audio.current === player && requested.current) fail();
      });
      return;
    }
    release.current = selectVoice(() => {
      requested.current = false;
      audio.current?.pause();
      setState("idle");
      setElapsed(0);
    });
    requested.current = true;
    setSpeed(1);
    setState("loading");
  }
  const controls = (
    <div
      data-voice-message=""
      className="relative flex max-w-full items-center rounded-[inherit]"
      style={{
        width: `${Math.max(showLoading ? 228 : loading || unavailable || failed ? 160 : seconds >= 10 ? 188 : 0, 86 + Math.round(16 * Math.sqrt(seconds)))}px`,
      }}
    >
      <button
        type="button"
        autoFocus={focusPreview}
        ref={primary}
        data-testid="voice-message"
        aria-label={`${previewLabel ? previewLabel + " · " : ""}${showLoading ? t("common.loading") + " · " : ""}${label} · ${t("voiceCapture.title")} ${seconds}″${unheard ? " · " + t("voiceCapture.unplayed") : ""}${selected ? " · " + t("voiceCapture.remaining", { count: remaining }) : ""}`}
        title={label}
        aria-disabled={blocked}
        onClick={toggle}
        className={`relative flex min-h-11 min-w-0 flex-1 items-center justify-between gap-3 rounded-[inherit] px-3.5 text-sm font-medium tabular-nums transition-colors hover:bg-current/5 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring aria-disabled:opacity-60 ${onRight ? "flex-row-reverse" : ""}`}
      >
        {unheard && (
          <span
            aria-hidden
            className="absolute top-2 right-2 size-1.5 rounded-full bg-signal"
          />
        )}
        {unavailable ? (
          <CircleAlert className="size-4" />
        ) : buffering ? (
          <Pause className="size-4 shrink-0" fill="currentColor" />
        ) : loading ? (
          <LoaderCircle className="size-4 motion-safe:animate-spin" />
        ) : failed ? (
          <RotateCcw className="size-4 text-destructive" />
        ) : playing ? (
          <span className="flex items-center gap-1">
            <Pause className="size-4" fill="currentColor" />
            <span
              aria-hidden
              className="flex h-4 items-center gap-0.5 motion-reduce:hidden"
            >
              {[0, 1, 2].map((i) => (
                <span
                  key={i}
                  className="w-0.5 rounded-full bg-current transition-[height] duration-200"
                  style={{
                    height:
                      4 + Math.round(10 * Math.abs(Math.sin(elapsed * 6 + i))),
                  }}
                />
              ))}
            </span>
          </span>
        ) : state === "paused" || previewUrl ? (
          <Play className="size-4" fill="currentColor" />
        ) : (
          <svg
            aria-hidden="true"
            width="20"
            height="20"
            viewBox="0 0 20 20"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            className={onRight ? "-scale-x-100" : ""}
          >
            <path d="M4 9a2 2 0 0 1 0 2M8 6a6 6 0 0 1 0 8M12 3a10 10 0 0 1 0 14" />
          </svg>
        )}
        {loading || unavailable || failed || buffering ? (
          <span className="min-w-0 text-xs leading-tight [overflow-wrap:anywhere]">
            {showLoading ? t("common.loading") + " · " + label : label} ·{" "}
            {remaining}″
          </span>
        ) : (
          <span>{remaining}″</span>
        )}
        {(playing || state === "paused") && (
          <span className="absolute inset-x-2 bottom-1 h-0.5 overflow-hidden rounded bg-current/20">
            <span
              className="block h-full bg-current"
              style={{
                width: `${Math.min(100, (elapsed / seconds) * 100)}%`,
              }}
            />
          </span>
        )}
        {url && (
          <audio
            ref={audio}
            src={url}
            onWaiting={() => {
              if (requested.current) setState("buffering");
            }}
            onPlaying={(e) => {
              if (!requested.current) {
                e.currentTarget.pause();
                return;
              }
              e.currentTarget.playbackRate = speed;
              if (incoming && !heard.has(heardKey)) {
                if (heard.size >= 512)
                  heard.delete(heard.values().next().value!);
                heard.add(heardKey);
                setListenedKey(heardKey);
              }
              setState("playing");
            }}
            onPause={(e) => {
              if (!e.currentTarget.paused) return;
              requested.current = false;
              setState((s) =>
                s === "playing" || s === "loading" || s === "buffering"
                  ? "paused"
                  : s,
              );
            }}
            onTimeUpdate={(e) => setElapsed(e.currentTarget.currentTime)}
            onEnded={() => {
              requested.current = false;
              release.current?.();
              setElapsed(0);
              setState("idle");
            }}
            onError={() => {
              fail();
            }}
          />
        )}
      </button>
      {(playing || state === "paused") && (
        <progress
          className="sr-only"
          max={seconds}
          value={Math.min(seconds, elapsed)}
          aria-label={t("voiceCapture.title")}
          aria-valuetext={t("voiceCapture.remaining", { count: remaining })}
        />
      )}
      <span role="status" className="sr-only">
        {failed ? label : ""}
      </span>
      {(playing || state === "paused") && seconds >= 10 && (
        <button
          type="button"
          ref={speedControl}
          aria-label={t("voiceCapture.speed") + " " + speed + "×"}
          className="shrink-0 min-h-10 min-w-11 rounded-lg text-xs font-medium tabular-nums hover:bg-current/5 focus-visible:ring-2 focus-visible:ring-ring"
          onClick={() => {
            const rate = speed === 1 ? 1.5 : speed === 1.5 ? 2 : 1;
            setSpeed(rate);
            if (audio.current) audio.current.playbackRate = rate;
          }}
        >
          {speed}×
        </button>
      )}
    </div>
  );
  return (
    <div
      data-voice-caption={candidate ? "" : undefined}
      className="min-w-0 max-w-full rounded-[inherit]"
    >
      {controls}
      {candidate &&
        caption?.key === heardKey &&
        caption.failed &&
        !selected && (
          <button
            type="button"
            className="mx-2 mb-1 min-h-9 text-sm underline"
            onClick={() => {
              primary.current?.focus({ preventScroll: true });
              setCaption(undefined);
            }}
          >
            {t("voiceCapture.retryCaption")}
          </button>
        )}
      {candidate && cachedText && <Caption key={heardKey} text={cachedText} />}
    </div>
  );
}

function Caption({ text }: { text: string }) {
  const { t } = useTranslation();
  const [expanded, setExpanded] = useState(false);
  const [long, setLong] = useState(false);
  const ref = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    const node = ref.current;
    if (!node || expanded) return;
    const measure = () => setLong(node.scrollHeight > node.clientHeight + 1);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(node);
    return () => observer.disconnect();
  }, [expanded, text]);
  return (
    <div className="mx-2 mb-1 max-w-sm border-t border-current/15 pt-2 text-sm">
      <p
        dir="auto"
        data-copy-excerpt=""
        ref={ref}
        className={
          "select-text whitespace-pre-wrap [overflow-wrap:anywhere] " +
          (expanded ? "" : "line-clamp-3")
        }
      >
        {text}
      </p>
      {long && (
        <button
          type="button"
          aria-expanded={expanded}
          className="mt-1 font-medium underline-offset-2 hover:underline"
          onClick={() => setExpanded(!expanded)}
        >
          {t(expanded ? "voiceCapture.lessText" : "voiceCapture.moreText")}
        </button>
      )}
    </div>
  );
}
