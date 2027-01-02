// Shared, non-component helpers for file/media messages: type sniffing from the file
// name, the inline-render size gate, a file glyph, and the lazy decrypted-bytes blob-URL
// hook. Kept out of MediaPreview.tsx so that file can export only its component (the
// react-refresh rule flags mixing component + non-component exports in one module).
import { useEffect, useRef, useState } from "react";
import { MediaObjectUrlCache } from "./mediaObjectUrlCache";
import {
  FileArchive,
  FileAudio,
  FileImage,
  FileText,
  FileVideo,
  File as FileIcon,
  Folder,
} from "lucide-react";
import { chat } from "@/lib/api";
import {
  isRefreshVisible,
  RECOVERY_REFRESH_MS,
  startRecoveryRefresh,
} from "@/lib/recoveryRefresh";
import { subscribeSyncInvalidation } from "@/lib/syncInvalidation";
import { isDirectoryAttachment } from "@/lib/directoryAttachment";
import {
  IMAGE_INLINE_CAP,
  isImage,
  isVideo,
  mediaMimeFromName,
} from "@/lib/mediaTypes";
import { useAuth } from "@/store/auth";
import { useChat, captureChatOwnership } from "@/store/chat";

/** Best-effort MIME from a file name. The inline <video>/<img> blob URL MUST carry a type,
 * or macOS WKWebView can't pick a decoder and the video silently won't play. Used as a
 * fallback when the manifest's mime is missing/empty. */
export function mimeFromName(name: string): string | undefined {
  return mediaMimeFromName(name);
}

/** The MIME to type the inline blob with. Prefer the name-derived type for known image/video
 * extensions, because the manifest MIME has historically been a generic
 * `application/octet-stream` — and an `<video>` blob typed octet-stream silently won't decode
 * in WKWebView (an `<img>` byte-sniffs, so images were unaffected). Falls back to the manifest
 * MIME for unknown extensions. */
export function blobMime(
  name: string,
  manifestMime?: string,
): string | undefined {
  return mimeFromName(name) ?? manifestMime;
}

// Only fetch the whole file into memory for inline rendering when it's small enough.
// The host enforces its inline read budget. Check the narrower preview budget
// before requesting decrypted bytes over IPC.

const VIDEO_INLINE_CAP = 50 * 1024 * 1024; // 50 MB

/** Whether an image/video of `size` bytes is small enough to fetch + render inline. */
export function withinInlineCap(name: string, size: number): boolean {
  if (isImage(name)) return size <= IMAGE_INLINE_CAP;
  if (isVideo(name)) return size <= VIDEO_INLINE_CAP;
  return false;
}

/** Pick an on-brand file glyph from the extension. */
export function fileGlyph(name: string, mime?: string) {
  const ext = name.toLowerCase().split(".").pop() ?? "";
  const cls = "h-4 w-4 shrink-0 text-signal";
  if (mime && isDirectoryAttachment(mime)) return <Folder className={cls} />;
  if (isImage(name)) return <FileImage className={cls} />;
  if (/^(mp4|mov|mkv|webm|avi|m4v|ogv)$/.test(ext))
    return <FileVideo className={cls} />;
  if (/^(mp3|wav|flac|aac|ogg|m4a)$/.test(ext))
    return <FileAudio className={cls} />;
  if (/^(zip|tar|gz|7z|rar|bz2|xz)$/.test(ext))
    return <FileArchive className={cls} />;
  if (/^(txt|md|pdf|doc|docx|csv|json|log)$/.test(ext))
    return <FileText className={cls} />;
  return <FileIcon className={cls} />;
}

// Captured posters are cached by the file's stable conversation id, so a video row that
// scrolls out of and back into the virtualized list (Virtuoso unmounts it) reuses the JPEG
// instead of decoding the whole clip again. Failures are remembered too, to skip re-decoding
// a clip whose poster failed. Bounded by a small FIFO cap (posters are tiny but unbounded
// growth over a long session is avoided).
type VideoPosterFrame = { poster: string; width: number; height: number };
const POSTER_CACHE = new Map<string, VideoPosterFrame>();
const POSTER_FAILED = new Map<string, number>();
const POSTER_RETRY_MS = 30_000;
const POSTER_CACHE_MAX = 64;
const POSTER_MAX_EDGE = 1280;

/** A chat thumbnail needs fewer pixels than the video frame it came from. */
export function posterCanvasSize(width: number, height: number) {
  const scale = Math.min(1, POSTER_MAX_EDGE / Math.max(width, height));
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

/** An available poster lets a remounted video skip the full IPC read until playback. */
export function cachedVideoPoster(fileConv: string) {
  return POSTER_CACHE.get(fileConv);
}

function rememberPoster(key: string, data: VideoPosterFrame) {
  if (POSTER_CACHE.size >= POSTER_CACHE_MAX) {
    const oldest = POSTER_CACHE.keys().next().value;
    if (oldest !== undefined) POSTER_CACHE.delete(oldest);
  }
  POSTER_FAILED.delete(key);
  POSTER_CACHE.set(key, data);
}

/** Reuse the interactive player's decoded frame when off-screen capture failed. */
export function captureVideoPoster(
  video: HTMLVideoElement,
  key?: string | null,
) {
  try {
    const cached = key && cachedVideoPoster(key);
    if (cached) return cached;
    const { videoWidth: width, videoHeight: height } = video;
    if (!width || !height) return null;
    const canvas = document.createElement("canvas");
    const size = posterCanvasSize(width, height);
    canvas.width = size.width;
    canvas.height = size.height;
    const context = canvas.getContext("2d");
    if (!context) return null;
    context.drawImage(video, 0, 0, size.width, size.height);
    const poster = canvas.toDataURL("image/jpeg", 0.7);
    if (poster === "data:,") return null;
    const data = { poster, width, height };
    if (key) rememberPoster(key, data);
    return data;
  } catch {
    return null;
  }
}

/** Capture a poster frame for a video object URL. `<video preload="metadata">` paints a
 * blank/black frame in the webview, and frame 0 is often a black fade-in — so we decode the
 * video off-screen, seek a little past the start, and draw that frame to a canvas (a JPEG
 * data URL). A timeout or canvas failure says nothing about interactive playback.
 * `cacheKey` (the file's stable conversation id) memoizes the result across remounts.
 * Returns `{ poster: null, failed: false }` while still working. */
export function useVideoPoster(
  url: string | null,
  cacheKey?: string | null,
): {
  poster: string | null;
  failed: boolean;
  width?: number;
  height?: number;
} {
  const [frame, setFrame] = useState<
    (VideoPosterFrame & { url: string }) | null
  >(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    setFrame(null);
    setFailed(false);
    if (!url) return;
    const sourceUrl = url;
    // Reuse a previously captured poster / known failure for this file (no re-decode).
    if (cacheKey) {
      const cached = POSTER_CACHE.get(cacheKey);
      if (cached) {
        setFrame({ ...cached, url });
        return;
      }
      if ((POSTER_FAILED.get(cacheKey) ?? 0) > Date.now()) {
        setFailed(true);
        return;
      }
    }
    let alive = true;
    let settled = false;
    const v = document.createElement("video");
    v.muted = true;
    v.playsInline = true;
    v.preload = "auto";
    v.src = url;

    // Exactly-once teardown: stop the safety timer and the error listener, then release the
    // element. CRITICAL: this must run on SUCCESS too — otherwise the 5s timer (or the
    // `error` that `release()` itself can dispatch) later fires `fail()` and flips `failed`
    // true on an already-captured frame.
    const finish = () => {
      if (settled) return;
      settled = true;
      window.clearTimeout(timer);
      v.removeEventListener("loadeddata", onLoaded);
      v.removeEventListener("error", fail);
      v.removeEventListener("seeked", grab);
      v.removeAttribute("src");
      v.load();
    };
    function fail() {
      if (settled) return;
      finish();
      if (cacheKey) {
        if (
          POSTER_FAILED.size >= POSTER_CACHE_MAX &&
          !POSTER_FAILED.has(cacheKey)
        ) {
          const oldest = POSTER_FAILED.keys().next().value;
          if (oldest !== undefined) POSTER_FAILED.delete(oldest);
        }
        POSTER_FAILED.set(cacheKey, Date.now() + POSTER_RETRY_MS);
      }
      if (alive) setFailed(true);
    }
    function grab() {
      if (settled) return;
      const data = captureVideoPoster(v, cacheKey);
      if (!data) return fail();
      finish();
      if (alive) setFrame({ ...data, url: sourceUrl });
    }
    function onLoaded() {
      // Seek a touch past the start to dodge a black intro frame (clamped to the duration).
      const target = Number.isFinite(v.duration)
        ? Math.min(0.5, v.duration / 2)
        : 0.1;
      v.addEventListener("seeked", grab, { once: true });
      try {
        v.currentTime = target;
      } catch {
        grab();
      }
    }
    v.addEventListener("loadeddata", onLoaded);
    v.addEventListener("error", fail);
    // A timeout only suppresses another capture until a later mount.
    const timer = window.setTimeout(fail, 5000);
    return () => {
      alive = false;
      finish();
    };
  }, [url, cacheKey]);
  const current = frame?.url === url ? frame : null;
  return {
    poster: current?.poster ?? null,
    width: current?.width,
    height: current?.height,
    failed,
  };
}
// Reuse is deliberately opt-in: protected reveals retain their per-mount URLs.
const mediaUrls = new MediaObjectUrlCache({
  maxEntries: 64,
  maxBytes: 32 * 1024 * 1024,
  idleMs: 30_000,
});
export function clearIdleMediaPreviews() {
  mediaUrls.clearIdle();
  POSTER_CACHE.clear();
  POSTER_FAILED.clear();
}

let stopMediaCleanup: (() => void) | undefined;
function observeMediaOwnership() {
  if (stopMediaCleanup) return;
  const invalidate = () => {
    mediaUrls.invalidateStale();
    POSTER_CACHE.clear();
    POSTER_FAILED.clear();
  };
  const stopAuth = useAuth.subscribe((state, previous) => {
    if (
      state.generation !== previous.generation ||
      state.user?.id !== previous.user?.id
    )
      invalidate();
  });
  const stopChat = useChat.subscribe((state, previous) => {
    if (
      state.runEpoch !== previous.runEpoch ||
      state.identityEpoch !== previous.identityEpoch ||
      state.ready !== previous.ready
    )
      invalidate();
  });
  stopMediaCleanup = () => {
    stopAuth();
    stopChat();
    mediaUrls.clear();
  };
}
if (import.meta.hot) import.meta.hot.dispose(() => stopMediaCleanup?.());

const deferredMediaRead = Symbol("defer hidden media read");

/** Serial durable-first reads use a short commit-race burst, then semantic/sparse recovery.
 * Cleanup prevents later fallback/blob creation; already-admitted native reads may finish. */
export function useFileObjectUrl(
  fileConv: string,
  enabled: boolean,
  mime?: string,
  options?: {
    onReadError?: (error: unknown) => void;
    /** Inspect authorized bytes during a private, non-shared read. */
    onBytes?: (bytes: ArrayBuffer) => void;
    retryKey?: number;
    preview?: boolean;
    /** Bounded reuse for ordinary previews; never enable for protected reveals. */
    reuse?: boolean;
  },
): string | null {
  const onBytes = useRef(options?.onBytes);
  const onReadError = useRef(options?.onReadError);
  useEffect(() => {
    onBytes.current = options?.onBytes;
    onReadError.current = options?.onReadError;
  }, [options?.onReadError, options?.onBytes]);
  const retryKey = options?.retryKey;
  const reuse = options?.reuse === true;
  const preview = options?.preview === true;
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const run = useChat((s) => s.runEpoch);
  const identityEpoch = useChat((s) => s.identityEpoch);
  const ready = useChat((s) => s.ready);
  const key = JSON.stringify([
    owner,
    generation,
    run,
    identityEpoch,
    fileConv,
    preview,
    mime,
    retryKey,
  ]);
  const [result, setResult] = useState<{
    key: string;
    url: string;
    ownership: { alive: boolean };
  } | null>(null);
  useEffect(() => {
    if (!enabled || !owner || !ready || !fileConv) return;
    if (reuse) observeMediaOwnership();
    const lease = captureChatOwnership();
    let alive = true;
    const ownership = { alive: true };
    let objectUrl: string | null = null;
    let releaseShared: (() => void) | undefined;
    let failures = 0;
    let inFlight = false;
    let dirty = false;
    let succeeded = false;
    let stopRecovery: (() => void) | undefined;
    const stopWaiting = () => {
      stopRecovery?.();
      stopRecovery = undefined;
    };
    const waitForRead = (delay: number | null) => {
      stopWaiting();
      stopRecovery = startRecoveryRefresh(() => void read(), {
        background: false,
        intervalMs: delay === null ? null : () => delay,
      });
    };
    const current = () =>
      alive && lease.current() && useChat.getState().runEpoch === run;
    const read = async () => {
      if (!current() || succeeded) return;
      if (!isRefreshVisible()) {
        if (!stopRecovery) waitForRead(null);
        return;
      }
      if (inFlight) {
        dirty = true;
        return;
      }
      stopWaiting();
      inFlight = true;
      dirty = false;
      try {
        const readBlob = async (admitted: () => boolean) => {
          // Shared loads start in a microtask, and the fallback is a second
          // native request. Either can cross a hide or minimize transition.
          if (!isRefreshVisible()) throw deferredMediaRead;
          if (preview) {
            const bytes = await chat.readMediaPreview(fileConv);
            return new Blob([bytes], { type: "image/png" });
          }
          let bytes: ArrayBuffer;
          try {
            bytes = await chat.readMedia(fileConv);
          } catch (error) {
            if (!admitted()) throw error;
            if (!isRefreshVisible()) throw deferredMediaRead;
            bytes = await chat.readFile(fileConv);
          }
          if (!reuse && admitted()) onBytes.current?.(bytes);
          return new Blob([bytes], mime ? { type: mime } : {});
        };
        if (reuse) {
          const shared = mediaUrls.acquire(
            key,
            readBlob,
            () => lease.current() && useChat.getState().ready,
          );
          releaseShared = shared.release;
          const url = await shared.result;
          if (!current() || !url) return;
          setResult({ key, url, ownership });
        } else {
          const blob = await readBlob(current);
          if (!current()) return;
          objectUrl = URL.createObjectURL(blob);
          setResult({ key, url: objectUrl, ownership });
        }
        succeeded = true;
        dirty = false;
        stopWaiting();
      } catch (error) {
        releaseShared?.();
        releaseShared = undefined;
        if (!current()) return;
        if (error === deferredMediaRead) {
          dirty = false;
          if (isRefreshVisible()) queueMicrotask(() => void read());
          else waitForRead(null);
          return;
        }
        onReadError.current?.(error);
        if (preview || !current()) return;
        waitForRead(failures < 3 ? 200 * 2 ** failures++ : RECOVERY_REFRESH_MS);
      } finally {
        inFlight = false;
        if (dirty && !succeeded && current() && !preview) void read();
      }
    };
    const unsubscribe = preview
      ? undefined
      : subscribeSyncInvalidation((change) => {
          if (change.owner === owner && change.kind === "files") void read();
        });
    void read();
    return () => {
      alive = false;
      ownership.alive = false;
      stopWaiting();
      unsubscribe?.();
      releaseShared?.();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [key, enabled, owner, ready, fileConv, mime, run, reuse, preview]);
  if (!enabled || !owner || !ready) return null;
  // Reused URLs are owned by the cache, which can revoke them independently of
  // a component render during session retirement. Never return a stale copy.
  if (reuse) return mediaUrls.peek(key);
  return result?.key === key && result.ownership.alive ? result.url : null;
}
