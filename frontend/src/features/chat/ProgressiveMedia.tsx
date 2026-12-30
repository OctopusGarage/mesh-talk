import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { requestEarlyThumbnail } from "./earlyThumbnail";
import { subscribeSyncInvalidation } from "@/lib/syncInvalidation";
import { macVideoRecovery } from "./macVideoRecovery";
import { isLinuxDesktop, isMacOverlay } from "@/lib/platform";
import type { linuxVideo } from "./linuxVideo";
import { chat } from "@/lib/api";
import { readWithDeadline } from "@/lib/readDeadline";
import { captureChatOwnership } from "@/store/chat";
import { captureRuntimeOwner } from "@/store/ownership";

/** Mount with a file key. Never cache partial bytes or a reader across owners. */
export function ProgressiveMedia({
  fileConv,
  video,
  videoSize,
  children,
  onPlaying,
  inlineThumbnail,
  receivedChunks = 0,
  available = false,
}: {
  fileConv: string;
  video: boolean;
  videoSize?: number;
  children?: ReactNode;
  onPlaying?: (value: boolean) => void;
  receivedChunks?: number;
  available?: boolean;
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
  const onPlayingRef = useRef(onPlaying);
  useEffect(() => {
    onPlayingRef.current = onPlaying;
  }, [onPlaying]);
  const linux = useRef<ReturnType<typeof linuxVideo> | undefined>(undefined);
  const mac = useRef<ReturnType<typeof macVideoRecovery> | undefined>(
    undefined,
  );
  const reader = useRef<string | undefined>(undefined);
  // A paused row can outlive its reader. Keep just the playhead for this
  // mounted offer, never a URL, media bytes or an old reader capability.
  const resume = useRef<{
    fileConv: string;
    current: () => boolean;
    seconds: number;
  } | null>(null);
  function restorePosition(clip: HTMLVideoElement, seekPoster: boolean) {
    if (
      !clip.paused ||
      clip.currentTime !== 0 ||
      !Number.isFinite(clip.duration) ||
      clip.duration <= 0
    )
      return;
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
      if (seekPoster) clip.currentTime = Math.min(0.04, clip.duration / 2);
    }
  }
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
  function checkPlayback(clip: HTMLVideoElement) {
    const point = resume.current;
    if (point) mac.current?.observe(clip, point, receivedChunks, available);
  }
  useEffect(() => {
    mac.current?.progress(receivedChunks, available);
  }, [receivedChunks, available]);
  const host = useRef<HTMLDivElement>(null);
  const [visible, setVisible] = useState(
    typeof IntersectionObserver === "undefined",
  );
  const [playing, setPlaying] = useState(false);
  const [failed, setFailed] = useState<"route" | "manual">();
  const attempts = useRef(0);
  const receivingVideo = receivedChunks > 0;
  const wasReceivingVideo = useRef(receivingVideo);
  useEffect(() => {
    const started = receivingVideo && !wasReceivingVideo.current;
    wasReceivingVideo.current = receivingVideo;
    if (!video || !visible || failed !== "route" || attempts.current >= 2)
      return;
    const lease = captureChatOwnership();
    let retired = false;
    function recover() {
      if (
        retired ||
        !lease.current() ||
        (resume.current && !resume.current.current())
      )
        return;
      retired = true;
      attempts.current++;
      setFailed(undefined);
    }
    const stop = subscribeSyncInvalidation((change) => {
      if (change.kind === "roster" && change.owner === lease.owner) recover();
    });
    window.addEventListener("online", recover);
    if (started) recover();
    return () => {
      retired = true;
      stop();
      window.removeEventListener("online", recover);
    };
  }, [failed, video, visible, receivingVideo]);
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
      if (disposed) {
        void chat.closeVideoReader(token).catch(() => {});
        return;
      }
      let stream: ReturnType<typeof linuxVideo> | undefined;
      release = () => {
        stream?.close();
        if (linux.current === stream) linux.current = undefined;
        if (reader.current === token) {
          reader.current = undefined;
          mac.current?.reset();
          mac.current = undefined;
        }
        void chat.closeVideoReader(token).catch(() => {});
      };
      reader.current = token;
      const url = convertFileSrc(token, "meshvideo");
      if (isMacOverlay() && url.startsWith("meshvideo:"))
        mac.current = macVideoRecovery(lease.current, () => {
          setPlaying(false);
          setFailed("manual");
          onPlayingRef.current?.(false);
        });
      const bridge =
        videoSize &&
        isLinuxDesktop() &&
        url.startsWith("meshvideo:") &&
        typeof MediaSource !== "undefined"
          ? await import("./linuxVideo")
          : undefined;
      if (disposed || !lease.current()) {
        if (!disposed) release?.();
        release = undefined;
        return;
      }
      if (bridge && videoSize) {
        stream = bridge.linuxVideo(
          token,
          videoSize,
          (reason) => {
            if (disposed || !lease.current()) return;
            setPlaying(false);
            setFailed(reason);
            onPlayingRef.current?.(false);
          },
          async () => {
            // The card coalesces progress notifications. On a failed seek
            // sample this file only, without publishing into the store.
            if (disposed || !lease.current()) return 0;
            const [status] = await readWithDeadline(() =>
              chat.fileStatuses([fileConv]),
            );
            return status?.done ?? 0;
          },
        );
        linux.current = stream;
      }
      setSource(stream?.url ?? url);
    };
    void load().catch(() => {
      if (!disposed && lease.current()) setFailed("route");
    });
    return () => {
      disposed = true;
      release?.();
      setSource(undefined);
    };
  }, [active, fileConv, video, videoSize]);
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
              if (!linux.current) restorePosition(clip, true);
            }}
            onLoadedData={({ currentTarget: clip }) => {
              // WebKitGTK can block while flushing a MediaSource seek before
              // GStreamer has initialized both tracks. Its first frame already
              // supplies a poster, so only restore an actual playhead here.
              if (linux.current) restorePosition(clip, false);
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
                void chat
                  .activateVideoReader(token)
                  .then(() => {
                    if (reader.current === token) linux.current?.advance(clip);
                  })
                  .catch(() => {
                    if (reader.current !== token) return;
                    setPlaying(false);
                    setFailed("manual");
                    onPlaying?.(false);
                  });
            }}
            onSeeking={({ currentTarget: clip }) => {
              mac.current?.reset(clip.currentTime);
              linux.current?.advance(clip, true);
            }}
            onTimeUpdate={({ currentTarget: clip }) => {
              rememberPosition(clip);
              checkPlayback(clip);
              linux.current?.advance(clip);
            }}
            onSeeked={({ currentTarget: clip }) => {
              rememberPosition(clip, true);
              mac.current?.reset(clip.currentTime);
              checkPlayback(clip);
            }}
            onEnded={() => {
              resume.current = null;
            }}
            onPause={({ currentTarget: clip }) => {
              mac.current?.reset();
              linux.current?.advance(clip);
              rememberPosition(clip);
              setPlaying(false);
              onPlaying?.(false);
            }}
            onError={({ currentTarget: clip }) => {
              rememberPosition(clip);
              setPlaying(false);
              setFailed(clip.error?.code === 2 ? "route" : "manual");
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
              setFailed("manual");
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
              onClick={() => {
                attempts.current = 0;
                setFailed(undefined);
              }}
            >
              {t("contactVisibility.retry")} · {t("files.playVideo")}
            </button>
          )}
        </>
      )}
    </div>
  );
}
