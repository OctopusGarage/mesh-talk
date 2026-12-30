import { convertFileSrc } from "@tauri-apps/api/core";
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { requestEarlyThumbnail } from "./earlyThumbnail";
import { subscribeSyncInvalidation } from "@/lib/syncInvalidation";
import { macVideoRecovery } from "./macVideoRecovery";
import { isLinuxDesktop, isMacOverlay } from "@/lib/platform";
import type { mediaSourceVideo } from "./mediaSourceVideo";
import { chat } from "@/lib/api";
import { readWithDeadline } from "@/lib/readDeadline";
import { captureChatOwnership } from "@/store/chat";
import { captureRuntimeOwner } from "@/store/ownership";

// WKWebView probes individual MP4 fields with many tiny requests. When
// mdat precedes moov these can repeatedly fetch the same remote tail chunk.
// Inspect only top-level box headers in one bounded read on this reader.
async function preferSegmentedMp4(token: string, size: number) {
  const limit = 4096;
  if (size <= limit) return false;
  const prefix = await chat.readVideoRange(token, 0, limit).catch(() => null);
  // A cold read can fail before the first chunk arrives. Let the bounded
  // segment parser handle uncertain placement rather than probing field by field.
  if (!prefix) return true;
  const view = new DataView(new Uint8Array(prefix).buffer);
  for (let offset = 0; offset + 8 <= view.byteLength;) {
    const type = view.getUint32(offset + 4);
    if (type === 0x6d6f6f76) return false; // moov
    let length = view.getUint32(offset);
    if (length === 1) {
      if (offset + 16 > view.byteLength) return false;
      length = Number(view.getBigUint64(offset + 8));
      if (length < 16) return false;
    }
    // Zero extends to EOF. Leave malformed layouts to WebKit.
    if (length < 8 || length > size - offset - 8) return false;
    if (type === 0x6d646174) return true; // mdat
    offset += length;
  }
  // Padding can put the next box beyond the prefix.
  return true;
}

/** Mount with a file key. Never cache partial bytes or a reader across owners. */
export function ProgressiveMedia({
  fileConv,
  video,
  videoSize,
  videoMime,
  children,
  onPlaying,
  inlineThumbnail,
  receivedChunks = 0,
  available = false,
}: {
  fileConv: string;
  video: boolean;
  videoSize?: number;
  videoMime?: string;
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
  const segmented = useRef<ReturnType<typeof mediaSourceVideo> | undefined>(
    undefined,
  );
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
    segmented.current?.notifyProgress(receivedChunks, available);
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
      if (disposed || !lease.current()) {
        void chat.closeVideoReader(token).catch(() => {});
        return;
      }
      let stream: ReturnType<typeof mediaSourceVideo> | undefined;
      release = () => {
        stream?.close();
        if (segmented.current === stream) segmented.current = undefined;
        if (reader.current === token) {
          reader.current = undefined;
          mac.current?.reset();
          mac.current = undefined;
        }
        void chat.closeVideoReader(token).catch(() => {});
      };
      reader.current = token;
      const url = convertFileSrc(token, "meshvideo");
      const native = url.startsWith("meshvideo:");
      const macOS = native && isMacOverlay();
      let segmentedPlayback = false;
      if (native && videoSize && typeof MediaSource !== "undefined") {
        segmentedPlayback =
          isLinuxDesktop() || (macOS && videoMime === "video/webm");
        if (macOS && videoMime === "video/mp4")
          segmentedPlayback = await preferSegmentedMp4(token, videoSize);
      }
      const bridge =
        segmentedPlayback && !disposed && lease.current()
          ? await import("./mediaSourceVideo")
          : undefined;
      if (disposed || !lease.current()) {
        if (!disposed) release?.();
        release = undefined;
        return;
      }
      const fail = (reason: "manual" | "route") => {
        if (disposed || !lease.current()) return;
        setPlaying(false);
        setFailed(reason);
        onPlayingRef.current?.(false);
      };
      if (bridge && videoSize) {
        stream = bridge.mediaSourceVideo(
          token,
          videoSize,
          fail,
          async () => {
            // The card coalesces progress notifications. On a failed read
            // sample this file only, without publishing into the store.
            if (disposed || !lease.current()) return null;
            const [status] = await readWithDeadline(() =>
              chat.fileStatuses([fileConv]),
            );
            if (disposed || !lease.current() || status?.unavailable)
              return null;
            // Export can reclaim all chunks. Neither a complete file nor a
            // reclaimed one can advance the download high-water mark.
            if (macOS && (status?.ready || !status?.total)) return Infinity;
            return status?.done ?? 0;
          },
          macOS,
        );
        segmented.current = stream;
      } else if (macOS) {
        mac.current = macVideoRecovery(lease.current, () => fail("manual"));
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
  }, [active, fileConv, video, videoSize, videoMime]);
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
              if (!segmented.current) restorePosition(clip, true);
            }}
            onLoadedData={({ currentTarget: clip }) => {
              // WebKitGTK can block while flushing a MediaSource seek before
              // GStreamer has initialized both tracks. Its first frame already
              // supplies a poster, so only restore an actual playhead here.
              if (segmented.current) restorePosition(clip, false);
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
                    if (reader.current === token)
                      segmented.current?.advance(clip);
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
              segmented.current?.advance(clip, true);
            }}
            onTimeUpdate={({ currentTarget: clip }) => {
              rememberPosition(clip);
              checkPlayback(clip);
              segmented.current?.advance(clip);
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
              segmented.current?.advance(clip);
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
