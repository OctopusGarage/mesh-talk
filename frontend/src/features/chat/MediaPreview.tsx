import { inlineImageFrame } from "@/lib/imageDimensions";
import {
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
  type SyntheticEvent,
} from "react";
import { AnimatePresence, motion } from "framer-motion";
import {
  Download,
  FolderOpen,
  Play,
  X,
  ZoomIn,
  ZoomOut,
  Maximize,
  Copy,
  Share2,
  Image as ImageIcon,
  ImageOff,
  ScanLine,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import type { OutgoingMediaPreview } from "@/store/outgoingMediaPreviews";
import { attachmentLabel } from "@/lib/directoryAttachment";
import { revealSavedAttachment, saveAttachment } from "@/lib/attachmentSave";
import { errorMessage } from "@/lib/error";
import { humanSize } from "@/lib/format";
import { ease, useMotionOK } from "@/lib/motion";
import { useChat, captureChatOwnership } from "@/store/chat";
import { markUnavailableFileError } from "@/store/fileAvailability";
import {
  ContextMenu,
  ContextMenuTrigger,
  ContextMenuContent,
  ContextMenuItem,
} from "@/components/ui/context-menu";
import { canCopyImage, copyImage } from "@/lib/imageClipboard";
import { ImageWaitSurface, ReceiveProgress } from "./ReceiveProgress";
import { isVideo } from "@/lib/mediaTypes";
import { isMacOverlay } from "@/lib/platform";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { ImageTextResult } from "./ImageTextResult";
import { ImageQrResult } from "./ImageQrResult";
import { captureVideoPoster, useVideoPoster } from "./mediaFile";
import { ProgressiveMedia } from "./ProgressiveMedia";
import { useMediaPreviewSource } from "./useMediaPreviewSource";
import { useImageViewport } from "./useImageViewport";
import {
  InlineMediaScrollingContext,
  decodedImageFor,
  forgetDecodedImage,
  rememberDecodedImage,
  type DecodedImage,
} from "./inlineMediaScrolling";

function useInlineImageDecode(
  fileConv: string,
  url: string | null,
  localPreview: OutgoingMediaPreview | undefined,
) {
  const [decoded, setDecoded] = useState<{
    url: string;
    selected?: boolean;
    image: DecodedImage;
  } | null>(null);
  const [failedSelected, setFailedSelected] = useState<string | null>(null);
  const selectedPreview =
    localPreview?.current() && failedSelected !== localPreview.url
      ? localPreview
      : undefined;
  const [selectedDecoded, setSelectedDecoded] = useState<{
    url: string;
    image: DecodedImage;
  } | null>(null);
  const ownedImage = (image: DecodedImage | undefined) =>
    image?.fileConv === fileConv && image.current() ? image : undefined;
  const previousImage = decodedImageFor(fileConv);
  const canonicalImage =
    decoded?.url === url
      ? ownedImage(decoded.image)
      : previousImage?.url === url
        ? previousImage
        : undefined;
  const selectedImage =
    selectedPreview &&
    ownedImage(
      selectedDecoded?.url === selectedPreview.url
        ? selectedDecoded.image
        : decodedImageFor(fileConv, selectedPreview.url),
    );
  const imageReady = !!url && !!canonicalImage;
  const imageSource = useRef<{
    fileConv: string;
    url: string | null;
    selectedUrl?: string;
  } | null>(null);
  useLayoutEffect(() => {
    imageSource.current = { fileConv, url, selectedUrl: selectedPreview?.url };
    return () => {
      imageSource.current = null;
    };
  }, [fileConv, url, selectedPreview?.url]);
  const imageLease = captureChatOwnership();
  const currentImage = (image: HTMLImageElement) =>
    !!url &&
    imageSource.current?.fileConv === fileConv &&
    imageSource.current.url === url &&
    image.getAttribute("src") === url &&
    imageLease.current();
  const rememberImage = (event: SyntheticEvent<HTMLImageElement>) => {
    const { naturalWidth: width, naturalHeight: height } = event.currentTarget;
    if (!url || !currentImage(event.currentTarget) || !width || !height) return;
    const image: DecodedImage = {
      fileConv,
      url,
      dimensions: [width, height],
      current: imageLease.current,
    };
    rememberDecodedImage(image);
    setDecoded({ url, selected: !!selectedPreview, image });
    if (selectedPreview?.current()) selectedPreview.release();
  };
  // An inline image whose codec the webview can't decode (e.g. HEIC outside Safari) fires
  // <img onError>; we then degrade to the same "can't preview — Save" card as video.
  const [failedImageUrl, setFailedImageUrl] = useState<string | null>(null);
  const imgFailed = !!url && failedImageUrl === url;
  const failImage = (event: SyntheticEvent<HTMLImageElement>) => {
    if (!url || !currentImage(event.currentTarget)) return;
    forgetDecodedImage(fileConv, url);
    setDecoded(null);
    setFailedImageUrl(url);
  };

  const rememberSelectedImage = (event: SyntheticEvent<HTMLImageElement>) => {
    const target = event.currentTarget;
    if (
      !selectedPreview?.current() ||
      !imageLease.current() ||
      imageSource.current?.fileConv !== fileConv ||
      imageSource.current.selectedUrl !== selectedPreview.url ||
      target.getAttribute("src") !== selectedPreview.url ||
      !target.naturalWidth ||
      !target.naturalHeight
    )
      return;
    const image: DecodedImage = {
      fileConv,
      url: selectedPreview.url,
      dimensions: [target.naturalWidth, target.naturalHeight],
      current: () => imageLease.current() && selectedPreview.current(),
    };
    rememberDecodedImage(image, selectedPreview.url);
    setSelectedDecoded({ url: selectedPreview.url, image });
  };
  const failSelectedImage = () => {
    if (selectedPreview?.current() && imageLease.current())
      setFailedSelected(selectedPreview.url);
  };
  return {
    imageReady,
    previousFrame: previousImage?.presentation?.frame,
    decodedDimensions: canonicalImage?.dimensions ?? selectedImage?.dimensions,
    decodedImage: canonicalImage ?? selectedImage,
    rememberSelectedImage,
    selectedPreview,
    replacedSelectedPreview: decoded?.url === url && decoded.selected,
    imgFailed,
    rememberImage,
    failImage,
    clearFailedImage: () => setFailedImageUrl(null),
    failSelectedImage,
  };
}

function useImageShareFile(url: string | null, displayName: string) {
  const [prepared, setPrepared] = useState<{
    url: string;
    file: File;
    current: () => boolean;
  } | null>(null);

  useEffect(() => {
    setPrepared(null);
    if (!url || !navigator.canShare || !navigator.share) return;
    const { current } = captureChatOwnership();
    if (!current()) return;
    const controller = new AbortController();
    void fetch(url, { signal: controller.signal })
      .then((response) => response.blob())
      .then((blob) => {
        if (controller.signal.aborted || !current()) return;
        const file = new File([blob], displayName, { type: blob.type });
        if (navigator.canShare({ files: [file] }))
          setPrepared({ url, file, current });
      })
      .catch(() => {});
    return () => controller.abort();
  }, [url, displayName]);

  return prepared?.url === url &&
    prepared.file.name === displayName &&
    prepared.current()
    ? prepared.file
    : null;
}

function wrapPreviewTab(
  event: Pick<KeyboardEvent, "shiftKey" | "preventDefault">,
  controls: NodeListOf<HTMLElement>,
) {
  const first = controls[0];
  const last = controls[controls.length - 1];
  const from = event.shiftKey ? first : last;
  const to = event.shiftKey ? last : first;
  if (to && document.activeElement === from) {
    event.preventDefault();
    to.focus();
  }
}

function OutgoingMediaPlaceholder({
  failed,
  unavailable,
  video,
}: {
  failed?: boolean;
  unavailable?: boolean;
  video: boolean;
}) {
  const { t } = useTranslation();
  const blocked = failed || unavailable;
  const Icon = blocked ? ImageOff : video ? Play : ImageIcon;
  const label = failed
    ? "message.fail.unknown"
    : unavailable
      ? "files.unavailable"
      : "transfer.imagePreparing";
  if (!blocked && !video)
    return (
      <>
        <ImageWaitSurface />
        <span role="status" className="sr-only">
          {t(label)}
        </span>
      </>
    );
  return (
    <div className="flex h-full w-full flex-col items-center justify-center gap-2 p-3 text-muted-foreground">
      <Icon className="h-6 w-6" aria-hidden="true" />
      <span role="status" className={blocked ? "text-xs" : "sr-only"}>
        {t(label)}
      </span>
    </div>
  );
}

/** Inline preview for a received image or small video. Both are clickable to open a
 * full-size lightbox — an image shows large, a video autoplays with controls. Images
 * retain a quiet status frame until the current source can display. Bytes are fetched
 * only when under the relevant size cap. */
export function MediaPreview({
  requestThumbnail = false,
  imageDimensions,
  fileConv,
  name,
  size,
  mime,
  readOnly = false,
  localPreview,
  preparing = false,
  outgoing = false,
  failed = false,
}: {
  fileConv: string;
  name: string;
  size: number;
  imageDimensions?: [number, number];
  requestThumbnail?: boolean;
  /** The manifest MIME; needed so the inline <video> blob is typed (else macOS won't play). */
  mime?: string;
  /** Non-interactive: render just the image / video poster — no click-to-enlarge, no play,
   *  no Save. Used by the history viewer, where media should look like the chat but isn't
   *  clickable. */
  readOnly?: boolean;
  localPreview?: OutgoingMediaPreview;
  preparing?: boolean;
  /** Outgoing state belongs to the message footer, never an artwork overlay. */
  outgoing?: boolean;
  failed?: boolean;
}) {
  const { t } = useTranslation();
  const displayName = attachmentLabel(
    name,
    mime ?? "",
    { media: true, size },
    t("message.sticker"),
  );
  const motionOK = useMotionOK();
  const setError = useChat((s) => s.setError);
  const video = isVideo(name);
  const [earlyFile, setEarlyFile] = useState<string>();
  const [qrImage, setQrImage] = useState<string | null>(null);
  const {
    cachedPoster,
    savedPath,
    status,
    available,
    withinCap,
    boundedPreview,
    lightbox,
    url,
    fullUrl,
    originalUnavailable,
    qrUrl,
    previewFailed,
    retryPreview,
    open,
    openOriginal,
    close,
  } = useMediaPreviewSource(fileConv, name, size, mime, (error) =>
    setError(t("files.couldntOpen", { error: errorMessage(error) })),
  );
  const {
    imageReady,
    previousFrame,
    decodedDimensions,
    decodedImage,
    rememberSelectedImage,
    selectedPreview,
    replacedSelectedPreview,
    imgFailed,
    rememberImage,
    failImage,
    clearFailedImage,
    failSelectedImage,
  } = useInlineImageDecode(
    fileConv,
    url,
    video || readOnly ? undefined : localPreview,
  );
  const frameClass = `relative ${outgoing && !video ? "w-48" : "w-80"} max-w-full overflow-hidden rounded-lg ${video ? "aspect-video bg-muted/40" : "aspect-[4/3] bg-card text-card-foreground ring-1 ring-inset ring-border"}`;
  const suppliedFrame = inlineImageFrame(imageDimensions);
  const decodedFrame = inlineImageFrame(decodedDimensions);
  // Header hints reserve space, but the owned displayed source settles its shape.
  // Preserve matching hints through at most one decoded pixel of thumbnail rounding.
  const matchingShape =
    imageDimensions &&
    decodedDimensions &&
    Math.abs(
      decodedDimensions[0] * imageDimensions[1] -
        decodedDimensions[1] * imageDimensions[0],
    ) <= Math.max(...imageDimensions);
  const resolvedFrame = video
    ? undefined
    : suppliedFrame && (!decodedFrame || matchingShape)
      ? suppliedFrame
      : (decodedFrame ?? previousFrame);
  const scrolling = useContext(InlineMediaScrollingContext);
  const [settledGeometry, setSettledGeometry] = useState({
    fileConv,
    frame:
      scrolling && !suppliedFrame && decodedImage?.presentation
        ? decodedImage.presentation.frame
        : resolvedFrame,
  });
  const deferGeometry =
    !suppliedFrame && scrolling && settledGeometry.fileConv === fileConv;
  if (
    !deferGeometry &&
    (settledGeometry.fileConv !== fileConv ||
      settledGeometry.frame?.width !== resolvedFrame?.width ||
      settledGeometry.frame?.height !== resolvedFrame?.height)
  ) {
    setSettledGeometry({ fileConv, frame: resolvedFrame });
  }
  // The viewport publishes scrolling=false only after capturing its reading anchor.
  // Legacy decode can then settle without moving rows against the active gesture.
  const frame = deferGeometry ? settledGeometry.frame : resolvedFrame;
  useLayoutEffect(() => {
    // Decode readiness and displayed geometry have different commit points.
    // Virtualized remounts must retain deferred geometry during the same gesture.
    if (decodedImage) decodedImage.presentation = { frame };
  }, [decodedImage, frame]);
  const frameStyle: CSSProperties | undefined = frame && {
    width: frame.width,
    aspectRatio: `${frame.width} / ${frame.height}`,
    padding: 0,
  };
  const frameProps = { "data-media-frame": "", style: frameStyle };
  const triggerRef = useRef<HTMLButtonElement>(null);
  const imageRef = useRef<HTMLImageElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const [selectedText, setSelectedText] = useState("");
  const shareFile = useImageShareFile(
    lightbox && !video ? fullUrl : null,
    displayName,
  );
  const [copying, setCopying] = useState(false);
  const [saving, setSaving] = useState(false);
  const nativeImageText = isMacOverlay();
  const [textPng, setTextPng] = useState<string | null>(null);
  useEffect(() => {
    setTextPng(null);
  }, [fullUrl, lightbox]);
  const extractText = () => {
    const image = imageRef.current;
    if (
      !image?.naturalWidth ||
      !image.naturalHeight ||
      !captureChatOwnership().current()
    )
      return;
    try {
      const ratio = Math.min(
        1,
        Math.sqrt(4_000_000 / (image.naturalWidth * image.naturalHeight)),
        2560 / Math.max(image.naturalWidth, image.naturalHeight),
      );
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.floor(image.naturalWidth * ratio));
      canvas.height = Math.max(1, Math.floor(image.naturalHeight * ratio));
      const context = canvas.getContext("2d");
      if (!context) throw new Error("Image export unavailable");
      context.drawImage(image, 0, 0, canvas.width, canvas.height);
      const png = canvas.toDataURL("image/png").split(",")[1];
      if (!png || png.length > 11_184_812)
        throw new Error("Image export exceeds limit");
      setQrImage(null);
      setTextPng(png);
    } catch {
      setError(t("files.textRecognitionFailed"));
    }
  };
  const [failedSource, setFailedSource] = useState<string | null>(null);
  const playbackFailed = !!url && failedSource === url;
  const [attempt, setAttempt] = useState(0);
  const playerRef = useRef<HTMLVideoElement>(null);
  // WebKitGTK can leave an autoplay element paused even at HAVE_ENOUGH_DATA.
  // Start only the dialog opened by the user. Keep native controls for gesture restrictions.
  useLayoutEffect(() => {
    const player = playerRef.current;
    if (!lightbox || !video || !url || !player || playbackFailed) return;
    let active = true;
    void player.play()?.catch((reason) => {
      if (
        active &&
        playerRef.current === player &&
        reason?.name === "NotSupportedError"
      )
        setFailedSource(url);
    });
    return () => {
      active = false;
    };
  }, [lightbox, video, url, attempt, playbackFailed]);
  const [original, setOriginal] = useState<{ url: string; failed: boolean }>();
  const closeLightbox = useCallback(() => {
    setOriginal(undefined);
    playerRef.current?.pause();
    setFailedSource(null);
    setQrImage(null);
    setTextPng(null);
    close();
    triggerRef.current?.focus();
  }, [close]);
  const recognizeQr = () => {
    if (!captureChatOwnership().current()) return;
    setQrImage(fileConv);
    open();
  };
  useLayoutEffect(() => {
    if (!lightbox) return;
    closeRef.current?.focus();
    const onKeyDown = (event: KeyboardEvent) => {
      if (video && event.key === "Tab") {
        const dialog = closeRef.current?.closest('[role="dialog"]');
        if (dialog)
          wrapPreviewTab(
            event,
            dialog.querySelectorAll<HTMLElement>(
              "button:not(:disabled), video[controls], a[href], input:not(:disabled)",
            ),
          );
      }
      if (event.key !== "Escape") return;
      if (document.querySelector('[data-image-actions][data-state="open"]'))
        return;
      event.preventDefault();
      event.stopPropagation();
      closeLightbox();
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
      // WebKit's recognized text belongs to this preview, including during exit.
      window.getSelection()?.removeAllRanges();
    };
  }, [lightbox, closeLightbox, video]);
  const { stageRef, view, dragging, reset, zoomBy, stageInput, backdropInput } =
    useImageViewport(lightbox && !video, imageRef, closeRef, closeLightbox);

  const copyFullImage = async () => {
    const lease = captureChatOwnership();
    if (!imageRef.current || copying || !lease.current()) return;
    setCopying(true);
    try {
      await copyImage(
        imageRef.current,
        t("settings.confirmCopyPrompt"),
        lease.current,
      );
    } catch {
      if (lease.current()) setError(t("common.copyFailed"));
    } finally {
      setCopying(false);
    }
  };
  const shareImage = async () => {
    const lease = captureChatOwnership();
    if (!shareFile || !lease.current()) return;
    try {
      await navigator.share({ files: [shareFile] });
    } catch (error) {
      if (
        lease.current() &&
        !(error instanceof DOMException && error.name === "AbortError")
      )
        setError(t("files.shareFailed"));
    }
  };
  // A thumbnail and its original may become ready in different frames.
  // Fade the backdrop without projecting a still-empty image into the dialog.
  const backdropTransition = { duration: motionOK ? 0.16 : 0.08, ease };

  // Save the media to disk. The filename/size/download live here in the detail view (not
  // under every bubble) — the chat shows just the media.
  const saveAs = async (openVideo = false) => {
    const lease = captureChatOwnership();
    if (!lease.current() || !available || saving) return;
    try {
      setSaving(true);
      await saveAttachment({ fileConv, name, mime, size, media: true }, lease, {
        mode: "as",
        ...(openVideo ? { openVideo: true } : {}),
      });
    } catch (e) {
      if (lease.current() && markUnavailableFileError(fileConv, e)) return;
      if (lease.current())
        setError(t("files.couldntSave", { error: errorMessage(e) }));
    } finally {
      setSaving(false);
    }
  };
  const reveal = () =>
    revealSavedAttachment(
      { fileConv, name, mime, size, media: true },
      captureChatOwnership(),
      (error) =>
        setError(t("files.couldntOpen", { error: errorMessage(error) })),
    );
  // The detail bar shown at the bottom of the lightbox: filename · size · download. Clicks
  // here don't dismiss the lightbox.
  const detailBar = (
    <div
      onClick={(e) => e.stopPropagation()}
      className="absolute inset-x-0 bottom-0 flex items-center gap-3 bg-gradient-to-t from-black/70 to-transparent px-5 pb-5 pt-12 text-white"
    >
      <span className="min-w-0 flex-1 truncate text-sm" title={displayName}>
        {displayName}
      </span>
      <span className="shrink-0 font-mono text-xs text-white/70">
        {humanSize(size)}
      </span>
      {savedPath && (
        <span
          className="min-w-0 max-w-48 truncate text-xs text-white/70"
          title={savedPath}
        >
          {savedPath}
        </span>
      )}
      <button
        type="button"
        data-testid="media-detail-save"
        disabled={saving}
        onClick={() => void (savedPath ? reveal() : saveAs())}
        title={
          savedPath ? t("files.savedTo", { path: savedPath }) : t("common.save")
        }
        className="flex shrink-0 items-center gap-1.5 rounded-md bg-white/15 px-2.5 py-1 text-xs font-medium hover:bg-white/25"
      >
        {savedPath ? (
          <FolderOpen className="h-3.5 w-3.5" />
        ) : (
          <Download className="h-3.5 w-3.5" />
        )}
        {savedPath ? t("files.reveal") : t("common.save")}
      </button>
    </div>
  );
  // Poster extraction may fail even when interactive playback works.
  const decodedPoster = useVideoPoster(
    video && !cachedPoster ? url : null,
    fileConv,
  );
  const {
    poster,
    width: videoWidth,
    height: videoHeight,
  } = cachedPoster ?? decodedPoster;

  // Shared "can't preview inline" card: a hint plus a reachable Save button, so a file is
  // never a dead end (no empty bubble, no broken-image icon).
  const unpreviewable = (msgKey: string, testid?: string) => (
    <div
      {...frameProps}
      className={`${frameClass} flex items-center gap-3 ${video ? "border px-3 py-2" : "flex-col justify-center p-5 text-center"}`}
      data-testid={testid}
    >
      {!video && (
        <ImageOff
          className="h-6 w-6 text-muted-foreground"
          aria-hidden="true"
        />
      )}
      <p
        role={!video ? "status" : undefined}
        className={`min-w-0 text-xs text-muted-foreground ${video ? "flex-1" : "max-w-full [overflow-wrap:anywhere]"}`}
      >
        {t(msgKey)}
      </p>
      {!readOnly && boundedPreview && (
        <button type="button" onClick={openOriginal}>
          {t("files.viewFullSize")}
        </button>
      )}
      {!readOnly && (
        <button
          type="button"
          data-testid="media-fallback-save"
          disabled={saving}
          onClick={() => void (savedPath ? reveal() : saveAs())}
          title={
            savedPath
              ? t("files.savedTo", { path: savedPath })
              : t("common.save")
          }
          aria-label={savedPath ? t("files.reveal") : t("common.save")}
          className="flex shrink-0 items-center gap-1.5 rounded-md border px-2 py-1 text-xs font-medium hover:bg-accent"
        >
          {savedPath ? (
            <FolderOpen className="h-3.5 w-3.5" />
          ) : (
            <Download className="h-3.5 w-3.5" />
          )}
          {savedPath ? t("files.reveal") : t("common.save")}
        </button>
      )}
    </div>
  );

  // This source is presentation-only: it never enables Save, lightbox or file readiness.
  const selectedArtwork =
    selectedPreview && !imageReady ? (
      <img
        key={selectedPreview.url}
        src={selectedPreview.url}
        onLoad={rememberSelectedImage}
        onError={failSelectedImage}
        alt={displayName}
        draggable={false}
        data-testid="outgoing-media-preview"
        className="absolute inset-0 h-full w-full select-none object-contain"
      />
    ) : null;
  if (
    video &&
    outgoing &&
    !readOnly &&
    localPreview?.current() &&
    !url &&
    !cachedPoster &&
    !available
  ) {
    return (
      <div className={frameClass} {...frameProps}>
        <video
          key={localPreview.url}
          data-testid="outgoing-video-preview"
          src={localPreview.url}
          aria-label={displayName}
          className="size-full object-contain"
          preload="metadata"
          playsInline
          controls
          onError={() => localPreview.release()}
        />
      </div>
    );
  }
  if (video && !withinCap) return unpreviewable("files.largeVideo");
  if (video && previewFailed && !url && !cachedPoster)
    return (
      <div>
        {unpreviewable("files.videoReadFailed")}
        <button type="button" onClick={retryPreview}>
          {t("contactVisibility.retry")}
        </button>
      </div>
    );
  // An image the webview couldn't decode (e.g. HEIC outside Safari).
  if (!video && (imgFailed || (previewFailed && !url && !lightbox))) {
    if (selectedArtwork)
      return (
        <div className={frameClass} {...frameProps}>
          {selectedArtwork}
          <div className="absolute inset-x-0 bottom-0 flex items-center justify-between gap-2 bg-card px-2 py-1 text-xs text-card-foreground">
            <span role="status">
              {t(imgFailed ? "files.imageUnsupported" : "files.unavailable")}
            </span>
            <button
              type="button"
              className="rounded px-1 underline underline-offset-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              onClick={() => {
                clearFailedImage();
                retryPreview();
              }}
            >
              {t("common.retry")}
            </button>
          </div>
        </div>
      );
    return unpreviewable(
      imgFailed ? "files.imageUnsupported" : "files.unavailable",
      "file-image-unsupported",
    );
  }
  if (video && (!available || (!url && !cachedPoster))) {
    if (outgoing)
      return (
        <div data-media-placeholder="" className={frameClass} {...frameProps}>
          <OutgoingMediaPlaceholder
            failed={failed}
            unavailable={status?.unavailable}
            video={video}
          />
        </div>
      );
    if (!available)
      return (
        <div
          {...frameProps}
          className={`${frameClass} flex flex-col justify-center p-2 text-xs`}
          title={displayName}
        >
          <span className="block truncate">{displayName}</span>
          {!failed && <ReceiveProgress status={status} />}
        </div>
      );
    return (
      <div
        {...frameProps}
        className={`${frameClass} flex items-center justify-center px-3 text-center text-xs text-muted-foreground`}
        role="status"
      >
        {t("common.loading")} {displayName}
      </div>
    );
  }

  if (video) {
    // A captured poster frame (see useVideoPoster); a neutral box while it's still loading.
    const thumb = poster ? (
      <img
        src={poster}
        alt={displayName}
        data-testid="file-video"
        className="h-full w-full object-contain"
      />
    ) : (
      <div data-testid="file-video" className="h-full w-full bg-muted" />
    );
    // A play badge marks it as a video (purely visual in read-only mode).
    const playBadge = (
      <span
        aria-hidden
        className="absolute inset-0 flex items-center justify-center"
      >
        <span className="rounded-full bg-black/55 p-3 text-white">
          <Play className="h-6 w-6 fill-current" />
        </span>
      </span>
    );
    // Read-only (history viewer): show the poster + badge, no click-to-play, no lightbox.
    if (readOnly) {
      return (
        <div className={frameClass} {...frameProps}>
          {thumb}
          {playBadge}
        </div>
      );
    }
    return (
      <>
        {/* Inline preview: the poster with a play badge. Click opens the fullscreen player —
            same interaction as an image's lightbox. */}
        <button
          type="button"
          onClick={open}
          ref={triggerRef}
          title={t("files.playVideo")}
          aria-label={t("files.playVideo")}
          {...frameProps}
          className={`${frameClass} block`}
        >
          <motion.div className="relative h-full w-full">
            {thumb}
            {playBadge}
          </motion.div>
        </button>
        <AnimatePresence>
          {lightbox && (
            <motion.div
              role="dialog"
              aria-modal="true"
              aria-label={displayName}
              data-testid="file-video-lightbox"
              onClick={closeLightbox}
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0, pointerEvents: "none" }}
              transition={backdropTransition}
              className="fixed inset-0 z-50 flex items-center justify-center bg-black/80 p-6"
            >
              <button
                type="button"
                aria-label={t("common.close")}
                ref={closeRef}
                className="absolute right-4 top-4 flex h-11 w-11 items-center justify-center rounded-full bg-background/80 text-foreground hover:bg-background"
              >
                <X className="h-4 w-4" />
              </button>
              {/* Stop clicks on the player from closing the lightbox (so controls work). */}
              <motion.div className="pointer-events-none flex h-full w-full items-center justify-center">
                {playbackFailed || (previewFailed && !url) ? (
                  <div
                    className="pointer-events-auto max-w-md space-y-4 text-center text-white"
                    data-testid="file-video-unsupported"
                    onClick={(event) => event.stopPropagation()}
                  >
                    <p role="alert">
                      {t(
                        url
                          ? "files.videoUnsupported"
                          : "files.videoReadFailed",
                      )}
                    </p>
                    <button
                      type="button"
                      className="rounded-md border px-3 py-2"
                      onClick={() => {
                        if (!url) retryPreview();
                        setFailedSource(null);
                        setAttempt((value) => value + 1);
                      }}
                    >
                      {t("contactVisibility.retry")}
                    </button>
                    <button
                      type="button"
                      disabled={saving}
                      className="ml-2 rounded-md border px-3 py-2"
                      onClick={() => void saveAs(true)}
                    >
                      {t("files.openVideo")}
                    </button>
                  </div>
                ) : (
                  <video
                    key={JSON.stringify([fileConv, attempt])}
                    onError={(event) => {
                      if (url && event.currentTarget === playerRef.current)
                        setFailedSource(url);
                    }}
                    onPlaying={({ currentTarget }) => {
                      if (
                        decodedPoster.failed &&
                        !poster &&
                        currentTarget === playerRef.current
                      )
                        captureVideoPoster(currentTarget, fileConv);
                    }}
                    ref={playerRef}
                    src={url ?? undefined}
                    poster={poster ?? undefined}
                    width={videoWidth}
                    height={videoHeight}
                    style={
                      videoWidth && videoHeight
                        ? {
                            aspectRatio: `${videoWidth} / ${videoHeight}`,
                            maxWidth: `min(100%, calc((100dvh - 3rem) * ${videoWidth / videoHeight}))`,
                          }
                        : undefined
                    }
                    controls
                    playsInline
                    data-testid="file-video-player"
                    onClick={(e) => e.stopPropagation()}
                    className="pointer-events-auto max-h-full max-w-full rounded-lg bg-black"
                  />
                )}
              </motion.div>
              {detailBar}
            </motion.div>
          )}
        </AnimatePresence>
      </>
    );
  }

  // An available Blob URL is not yet a displayable image. Keep the same local
  // surface until onLoad; a decoded URL skips preparation on virtualized remounts.
  const imageOpacity: CSSProperties = {
    opacity: imageReady ? 1 : 0,
  };
  const preparingImage = (
    <div
      aria-hidden={!!imageReady}
      key="preparation"
      className="image-preparation pointer-events-none absolute inset-0 flex items-center justify-center overflow-hidden rounded-lg bg-card text-card-foreground ring-1 ring-inset ring-border"
      style={{
        // Reveal the fully painted image beneath one dissolving surface. Fading
        // both layers would let the wallpaper bleed through halfway through.
        opacity: imageReady ? 0 : 1,
        transition:
          replacedSelectedPreview || earlyFile === fileConv || !motionOK
            ? undefined
            : "opacity 180ms cubic-bezier(0.22, 1, 0.36, 1)",
      }}
    >
      {selectedArtwork ||
        (!imageReady &&
          (outgoing ? (
            <OutgoingMediaPlaceholder
              failed={failed}
              unavailable={status?.unavailable}
              video={false}
            />
          ) : failed ? (
            <ImageOff
              className="size-6 text-muted-foreground"
              aria-label={t("message.fail.unknown")}
            />
          ) : (
            <ReceiveProgress
              status={status}
              presentation="image"
              size={size}
              preparing={preparing || available}
            />
          )))}
      {!imageReady &&
        (requestThumbnail || (available && earlyFile === fileConv)) && (
          <ProgressiveMedia
            key={fileConv}
            fileConv={fileConv}
            video={false}
            inlineThumbnail={{
              request: requestThumbnail,
              onDisplay: () => setEarlyFile(fileConv),
            }}
          />
        )}
    </div>
  );

  const inlineImage = url && (
    <img
      key={url}
      src={url}
      alt={displayName}
      data-testid="file-image"
      aria-hidden={!imageReady}
      onLoad={rememberImage}
      onError={failImage}
      className="absolute inset-0 m-auto h-auto max-h-full w-auto max-w-full select-none object-contain"
      style={imageOpacity}
    />
  );
  const dialogLease = lightbox ? captureChatOwnership() : undefined;
  const settleOriginal = (image: HTMLImageElement, failed: boolean) => {
    if (!fullUrl || image !== imageRef.current || !dialogLease?.current())
      return;
    setOriginal({ url: fullUrl, failed });
    if (!failed) reset();
  };
  const originalFailed =
    originalUnavailable || (original?.url === fullUrl && original.failed);
  const originalReady =
    !!fullUrl &&
    !originalFailed &&
    (original?.url === fullUrl || (fullUrl === url && imageReady));

  return (
    <>
      <div
        title={!url && !outgoing ? displayName : undefined}
        data-inline-image={url ? "" : undefined}
        data-media-placeholder={
          outgoing && !url && !selectedArtwork ? "" : undefined
        }
        className={frameClass}
        {...frameProps}
      >
        {readOnly
          ? inlineImage
          : url && (
              <button
                type="button"
                ref={triggerRef}
                onClick={open}
                title={t("files.viewFullSize")}
                aria-label={t("files.viewFullSize")}
                disabled={!imageReady}
                className="block h-full w-full rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
              >
                {inlineImage}
              </button>
            )}
        {preparingImage}
      </div>
      <AnimatePresence>
        {lightbox && (
          <motion.div
            role="dialog"
            aria-modal="true"
            aria-label={displayName}
            data-testid="file-image-lightbox"
            {...backdropInput}
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0, pointerEvents: "none" }}
            transition={backdropTransition}
            onKeyDown={(event) => {
              if (!textPng && ["+", "=", "-", "0"].includes(event.key)) {
                event.preventDefault();
                if (event.key === "0") reset();
                else zoomBy(event.key === "-" ? 0.8 : 1.25);
              }
              if (event.key === "Tab")
                wrapPreviewTab(
                  event,
                  event.currentTarget.querySelectorAll<HTMLElement>(
                    "button:not(:disabled), [tabindex='0']",
                  ),
                );
            }}
            className="fixed inset-0 z-50 flex items-center justify-center overflow-hidden bg-black/80 p-6"
          >
            <button
              ref={closeRef}
              type="button"
              aria-label={t("common.close")}
              onClick={closeLightbox}
              className="absolute right-4 top-4 flex h-11 w-11 items-center justify-center rounded-full bg-background/80 text-foreground hover:bg-background"
            >
              <X className="h-4 w-4" />
            </button>
            {textPng && (
              <ImageTextResult
                key={fullUrl}
                png={textPng}
                onClose={() => {
                  setTextPng(null);
                  closeRef.current?.focus();
                }}
              />
            )}
            {nativeImageText && (
              <button
                type="button"
                onClick={extractText}
                className="absolute left-6 top-4 rounded-md bg-background px-3 py-2 text-sm text-foreground hover:bg-accent"
              >
                {t("files.extractText")}
              </button>
            )}
            {qrImage === fileConv && (
              <ImageQrResult
                key={qrUrl}
                url={qrUrl}
                onClose={() => {
                  setQrImage(null);
                  closeRef.current?.focus();
                }}
                onOpenChat={closeLightbox}
              />
            )}
            <div
              ref={stageRef}
              className="absolute inset-x-6 bottom-24 top-16 flex items-center justify-center overflow-hidden"
              style={{ touchAction: "none" }}
              {...stageInput}
            >
              {!originalReady && (
                <span
                  role="status"
                  className="pointer-events-none absolute bottom-3 z-10 text-xs text-white"
                >
                  {originalFailed ? (
                    <span className="block rounded-full bg-black/70 px-3 py-1.5">
                      {t(
                        fullUrl
                          ? "files.imageUnsupported"
                          : "files.originalUnavailable",
                      )}
                    </span>
                  ) : (
                    <span className="image-original-wait relative block size-10 overflow-hidden rounded-full bg-black/70">
                      <span className="sr-only">
                        {t("transfer.imagePreparing")}
                      </span>
                      <ImageWaitSurface />
                    </span>
                  )}
                </span>
              )}
              <ContextMenu
                onOpenChange={(open) => {
                  if (open)
                    setSelectedText(window.getSelection()?.toString() ?? "");
                }}
              >
                <ContextMenuTrigger
                  asChild
                  onContextMenu={(event) => event.stopPropagation()}
                >
                  <div
                    data-testid="image-transform"
                    className="pointer-events-none flex h-full w-full items-center justify-center"
                    style={{
                      transform: `translate(${view.x}px, ${view.y}px) scale(${view.scale})`,
                      cursor:
                        view.scale > 1
                          ? dragging
                            ? "grabbing"
                            : "grab"
                          : "zoom-in",
                    }}
                  >
                    {!originalReady && imageReady && url && (
                      <span
                        aria-hidden="true"
                        data-testid="image-preview-backdrop"
                        className="absolute inset-0 m-auto bg-contain bg-center bg-no-repeat"
                        style={{
                          backgroundImage: `url("${url}")`,
                          maxWidth: suppliedFrame && imageDimensions?.[0],
                          maxHeight: suppliedFrame && imageDimensions?.[1],
                        }}
                      />
                    )}
                    {fullUrl && (
                      <img
                        key={fullUrl}
                        ref={imageRef}
                        draggable={false}
                        onLoad={(event) =>
                          settleOriginal(event.currentTarget, false)
                        }
                        onError={(event) =>
                          settleOriginal(event.currentTarget, true)
                        }
                        style={{
                          visibility: originalReady ? "visible" : "hidden",
                        }}
                        src={fullUrl}
                        alt={displayName}
                        onClick={(e) => e.stopPropagation()}
                        onCopy={
                          nativeImageText
                            ? (event) => {
                                const text = window.getSelection()?.toString();
                                if (!text) return;
                                event.preventDefault();
                                event.stopPropagation();
                                const lease = captureChatOwnership();
                                if (!lease.current()) return;
                                void copySensitiveText(
                                  text,
                                  t("settings.confirmCopyPrompt"),
                                  (value) =>
                                    event.clipboardData.setData(
                                      "text/plain",
                                      value,
                                    ),
                                ).catch(() => {
                                  if (lease.current())
                                    setError(t("common.copyFailed"));
                                });
                              }
                            : undefined
                        }
                        className={`pointer-events-auto max-h-full max-w-full rounded-lg object-contain${nativeImageText ? " select-text" : ""}`}
                      />
                    )}
                  </div>
                </ContextMenuTrigger>
                <ContextMenuContent
                  data-image-actions=""
                  className="z-[60]"
                  onCloseAutoFocus={(event) => {
                    event.preventDefault();
                    closeRef.current?.focus();
                  }}
                  onClick={(event) => event.stopPropagation()}
                >
                  {nativeImageText && (
                    <ContextMenuItem onSelect={extractText}>
                      <Copy className="h-4 w-4" />
                      {t("files.extractText")}
                    </ContextMenuItem>
                  )}
                  <ContextMenuItem onSelect={recognizeQr}>
                    <ScanLine className="h-4 w-4" />
                    {t("files.recognizeQr")}
                  </ContextMenuItem>
                  {canCopyImage() && (
                    <ContextMenuItem
                      disabled={copying}
                      onSelect={() => void copyFullImage()}
                    >
                      <Copy className="h-4 w-4" />
                      {t("files.copyImage")}
                    </ContextMenuItem>
                  )}
                  {nativeImageText && selectedText && (
                    <ContextMenuItem
                      onSelect={() => {
                        const lease = captureChatOwnership();
                        const text = selectedText;
                        if (text && lease.current())
                          void copySensitiveText(
                            text,
                            t("settings.confirmCopyPrompt"),
                          ).catch(() => {
                            if (lease.current())
                              setError(t("common.copyFailed"));
                          });
                      }}
                    >
                      <Copy className="h-4 w-4" />
                      {t("files.copyText")}
                    </ContextMenuItem>
                  )}
                  <ContextMenuItem
                    disabled={saving}
                    onSelect={() => void saveAs()}
                  >
                    <Download className="h-4 w-4" />
                    {t("files.saveAs")}
                  </ContextMenuItem>
                  {savedPath && (
                    <ContextMenuItem onSelect={() => void reveal()}>
                      <FolderOpen className="h-4 w-4" />
                      {t("files.reveal")}
                    </ContextMenuItem>
                  )}
                  {shareFile && (
                    <ContextMenuItem onSelect={() => void shareImage()}>
                      <Share2 className="h-4 w-4" />
                      {t("files.shareImage")}
                    </ContextMenuItem>
                  )}
                </ContextMenuContent>
              </ContextMenu>
            </div>
            <div
              role="group"
              aria-label={t("files.imageZoom")}
              className="pointer-events-none absolute inset-x-0 top-3 flex justify-center gap-1 text-white"
              onClick={(event) => event.stopPropagation()}
            >
              {(
                [
                  ["zoomOut", ZoomOut, () => zoomBy(0.8), view.scale <= 1],
                  ["fitToWindow", Maximize, reset, false],
                  ["zoomIn", ZoomIn, () => zoomBy(1.25), view.scale >= 8],
                  ["recognizeQr", ScanLine, recognizeQr, qrImage === fileConv],
                ] as const
              ).map(([label, Icon, action, disabled]) => (
                <button
                  key={label}
                  type="button"
                  aria-label={t(`files.${label}`)}
                  title={t(`files.${label}`)}
                  disabled={disabled}
                  onClick={action}
                  className="pointer-events-auto flex h-11 w-11 items-center justify-center rounded-md bg-black/60 hover:bg-white/20 disabled:opacity-40 focus-visible:outline-2 focus-visible:outline-white"
                >
                  <Icon className="h-4 w-4" />
                </button>
              ))}
              <span
                className="flex min-w-14 items-center justify-center rounded-md bg-black/60 text-xs tabular-nums"
                aria-live="polite"
              >
                {Math.round(view.scale * 100)}%
              </span>
            </div>
            {detailBar}
          </motion.div>
        )}
      </AnimatePresence>
    </>
  );
}
