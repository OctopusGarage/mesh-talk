import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { requestEarlyThumbnail } from "./earlyThumbnail";
import { chat } from "@/lib/api";
import { captureChatOwnership } from "@/store/chat";
import { captureRuntimeOwner } from "@/store/ownership";

/** Mount with a file key. Never cache partial bytes or a reader across owners. */
export function ProgressiveMedia({
  fileConv,
  video,
  children,
  onPlaying,
  inlineThumbnail,
}: {
  fileConv: string;
  video: boolean;
  children?: ReactNode;
  onPlaying?: (value: boolean) => void;
  inlineThumbnail?: {
    request: boolean;
    receiving?: boolean;
    onDisplay: () => void;
  };
}) {
  const { t } = useTranslation();
  const thumbnail = useRef<ReturnType<typeof requestEarlyThumbnail> | null>(
    null,
  );
  const reader = useRef<string | undefined>(undefined);
  // A paused row can outlive its reader. Keep just the playhead for this
  // mounted offer, never a URL, media bytes or an old reader capability.
  const resume = useRef<{
    fileConv: string;
    current: () => boolean;
    seconds: number;
  } | null>(null);
  function rememberPosition(clip: HTMLVideoElement, sought = false) {
    const point = resume.current;
    if (!point || clip.seeking) return;
    if (clip.ended) {
      resume.current = null;
      return;
    }
    // Errors can reset currentTime to zero before the error event arrives.
    const seconds = clip.currentTime;
    if (Number.isFinite(seconds) && (seconds > 0 || sought))
      point.seconds = seconds;
  }
  const host = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(
    typeof IntersectionObserver === "undefined",
  );
  const [playing, setPlaying] = useState(false);
  const [failed, setFailed] = useState(false);
  const [source, setSource] = useState<string>();
  useEffect(() => {
    if (!host.current || typeof IntersectionObserver === "undefined") return;
    const observer = new IntersectionObserver(([entry]) =>
      setVisible(entry.isIntersecting),
    );
    observer.observe(host.current);
    return () => observer.disconnect();
  }, []);
  // After completion, keep a displayed preview only until the local image loads.
  // Leaving view releases it and must not start another request on return.
  const [displayed, setDisplayed] = useState<string>();
  const active =
    (visible || playing) &&
    !failed &&
    (!inlineThumbnail ||
      inlineThumbnail.request ||
      (!!source && source === displayed));
  useEffect(() => {
    if (!active) return;
    if (!video) {
      const demand = requestEarlyThumbnail(fileConv, setSource);
      thumbnail.current = demand;
      return () => {
        thumbnail.current = null;
        demand.cancel();
        setSource(undefined);
      };
    }
    let disposed = false;
    const lease = captureChatOwnership();
    let release: (() => void) | undefined;
    const load = async () => {
      const token = await chat.openVideoReader(fileConv);
      release = () => {
        if (reader.current === token) reader.current = undefined;
        void chat.closeVideoReader(token).catch(() => {});
      };
      if (!disposed) reader.current = token;
      const url = convertFileSrc(token, "meshvideo");
      if (disposed || !lease.current()) {
        release();
        release = undefined;
        return;
      }
      setSource(url);
    };
    void load().catch(() => {
      if (!disposed) setFailed(true);
    });
    return () => {
      disposed = true;
      release?.();
      setSource(undefined);
    };
  }, [active, fileConv, video]);
  // A first verified chunk can arrive without a roster change. Only wake
  // an existing demand on the transition, never on each progress update.
  const receiving = !!inlineThumbnail?.receiving;
  const wasReceiving = useRef(receiving);
  useEffect(() => {
    if (receiving && !wasReceiving.current) thumbnail.current?.recover();
    wasReceiving.current = receiving;
  }, [receiving]);
  return (
    <div
      ref={host}
      data-video-reader={video || undefined}
      className={inlineThumbnail ? "absolute inset-0" : "w-full"}
    >
      {source && active ? (
        video ? (
          <video
            className="max-h-72 w-full rounded-md"
            src={source}
            aria-label={t("files.playVideo")}
            controls
            playsInline
            preload="metadata"
            onLoadedMetadata={({ currentTarget: clip }) => {
              // Seek once within the fresh reader's speculative budget. A
              // decoder reset must not overwrite a user's existing seek.
              if (
                clip.paused &&
                clip.currentTime === 0 &&
                Number.isFinite(clip.duration) &&
                clip.duration > 0
              ) {
                const point = resume.current;
                if (
                  point?.fileConv === fileConv &&
                  point.current() &&
                  point.seconds > 0 &&
                  point.seconds < clip.duration
                ) {
                  clip.currentTime = point.seconds;
                } else {
                  resume.current = null;
                  clip.currentTime = Math.min(0.04, clip.duration / 2);
                }
              }
            }}
            onPlay={({ currentTarget: clip }) => {
              resume.current = {
                fileConv,
                current: captureRuntimeOwner().current,
                seconds: clip.currentTime,
              };
              setPlaying(true);
              onPlaying?.(true);
              const token = reader.current;
              if (token)
                void chat.activateVideoReader(token).catch(() => {
                  if (reader.current !== token) return;
                  setPlaying(false);
                  setFailed(true);
                  onPlaying?.(false);
                });
            }}
            onTimeUpdate={({ currentTarget: clip }) => rememberPosition(clip)}
            onSeeked={({ currentTarget: clip }) => rememberPosition(clip, true)}
            onEnded={() => {
              resume.current = null;
            }}
            onPause={({ currentTarget: clip }) => {
              rememberPosition(clip);
              setPlaying(false);
              onPlaying?.(false);
            }}
            onError={({ currentTarget: clip }) => {
              rememberPosition(clip);
              setPlaying(false);
              setFailed(true);
              onPlaying?.(false);
            }}
          />
        ) : (
          <img
            key={source}
            className={
              inlineThumbnail
                ? "size-full bg-card object-contain"
                : "max-h-48 w-full rounded-md object-contain"
            }
            style={
              inlineThumbnail && displayed !== source
                ? { visibility: "hidden" }
                : undefined
            }
            onLoad={
              inlineThumbnail
                ? () => {
                    setDisplayed(source);
                    inlineThumbnail.onDisplay();
                  }
                : undefined
            }
            src={source}
            alt=""
            onError={() => {
              setPlaying(false);
              setFailed(true);
              onPlaying?.(false);
            }}
          />
        )
      ) : (
        <>
          {children}
          {failed && video && (
            <button
              type="button"
              className="my-1 rounded-md border px-2 py-1 text-xs"
              onClick={() => setFailed(false)}
            >
              {t("contactVisibility.retry")} · {t("files.playVideo")}
            </button>
          )}
        </>
      )}
    </div>
  );
}
