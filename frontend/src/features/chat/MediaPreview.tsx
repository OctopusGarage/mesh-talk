import { focusWithoutScroll } from "@/components/ui/focus-restoration";
import { inlineImageFrame } from "@/lib/imageDimensions";
import {
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useId,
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
  ClipboardCopy,
  FileText,
  Share2,
  Image as ImageIcon,
  ImageOff,
  QrCode,
  Ellipsis,
  LoaderCircle,
  ScanText,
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
  ContextMenuSeparator,
} from "@/components/ui/context-menu";
import { canCopyImage, copyImage } from "@/lib/imageClipboard";
import { ImageWaitSurface, ReceiveProgress } from "./ReceiveProgress";
import { isVideo } from "@/lib/mediaTypes";
import { isMacOverlay } from "@/lib/platform";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { ImageTextResult } from "./ImageTextResult";
import {
  imageMenuSelection,
  useImageText,
  selectedImageText,
  transcript,
} from "./useImageText";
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
  const imageDecoded = !!url && !!canonicalImage;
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
    imageDecoded,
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
  if (
    to &&
    (document.activeElement === from ||
      !Array.from(controls).some((control) =>
        control.contains(document.activeElement),
      ))
  ) {
    event.preventDefault();
    to.focus({ preventScroll: true });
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
  temporaryReveal = false,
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
  temporaryReveal?: boolean;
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
  const triggerRef = useRef<HTMLButtonElement>(null);
  const surfaceRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLButtonElement>(null);
  const qrRef = useRef<HTMLButtonElement>(null);
  const menuFocus = useRef<HTMLElement | null>(null);
  const [review, setReview] = useState(false);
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
  } = useMediaPreviewSource(fileConv, name, size, mime, (error) => {
    setError(t("files.couldntOpen", { error: errorMessage(error) }));
    triggerRef.current?.focus({ preventScroll: true });
  });
  const {
    imageDecoded,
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
  const frameChanged =
    settledGeometry.frame?.width !== resolvedFrame?.width ||
    settledGeometry.frame?.height !== resolvedFrame?.height;
  if (
    !deferGeometry &&
    (settledGeometry.fileConv !== fileConv || frameChanged)
  ) {
    setSettledGeometry({ fileConv, frame: resolvedFrame });
  }
  // The viewport publishes scrolling=false only after capturing its reading anchor.
  // Legacy decode can then settle without moving rows against the active gesture.
  // Reveal pixels and enable opening in the same commit as their fitted frame.
  // A cached image whose frame already fits stays visible throughout scrolling.
  const waitingForFrame = deferGeometry && frameChanged;
  const imageReady = imageDecoded && !waitingForFrame;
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
  const imageRef = useRef<HTMLImageElement>(null);
  const closeRef = useRef<HTMLButtonElement>(null);
  const [menuSelection, setMenuSelection] =
    useState<ReturnType<typeof imageMenuSelection>>();
  const shareFile = useImageShareFile(
    lightbox && !video ? fullUrl : null,
    displayName,
  );
  const [copying, setCopying] = useState(false);
  const [saving, setSaving] = useState(false);
  const nativeImageText = isMacOverlay();
  const [failedSource, setFailedSource] = useState<string | null>(null);
  const playbackFailed = !!url && failedSource === url;
  const [attempt, setAttempt] = useState(0);
  const playerRef = useRef<HTMLVideoElement>(null);
  const retryRef = useRef<HTMLButtonElement>(null);
  const videoFallback = playbackFailed || (previewFailed && !url);
  useLayoutEffect(() => {
    if (!lightbox || !video) return;
    if (videoFallback && document.activeElement === document.body)
      retryRef.current?.focus({ preventScroll: true });
    else if (
      !videoFallback &&
      attempt &&
      document.activeElement === document.body
    )
      playerRef.current?.focus({ preventScroll: true });
  }, [videoFallback, lightbox, video, attempt]);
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
  const textSource =
    nativeImageText &&
    lightbox &&
    !video &&
    !readOnly &&
    fullUrl &&
    original?.url === fullUrl &&
    !original.failed &&
    !originalUnavailable
      ? fullUrl
      : null;
  const {
    regions,
    highlight,
    toggle,
    retrying,
    current: textCurrent,
  } = useImageText(textSource, imageRef);
  const reviewSession = useChat((s) =>
    lightbox && !video ? `${s.runEpoch}:${s.identityEpoch}` : null,
  );
  const priorSession = useRef(reviewSession);
  const recognitionStatus = useId();
  const [copyFailed, setCopyFailed] = useState(false);
  const unsaved = useRef(false);
  const acknowledged = useRef<string | undefined>(undefined);
  const [canCopyDraft, setCanCopyDraft] = useState(false);
  const [receipt, setReceipt] = useState<{ action: string }>();
  useEffect(() => {
    if (!receipt) return;
    const timer = window.setTimeout(() => setReceipt(undefined), 1600);
    return () => window.clearTimeout(timer);
  }, [receipt]);
  const copiedSelection = useCallback((all: boolean) => {
    setCopyFailed(false);
    setReceipt({ action: all ? "files.copyAllText" : "files.copySelected" });
  }, []);
  const copyError = useCallback(() => {
    setReceipt(undefined);
    setCopyFailed(true);
    setError(t("common.copyFailed"));
  }, [setError, t]);
  const copySequence = useRef(0);
  const beginCopy = useCallback(() => {
    const request = ++copySequence.current;
    setReceipt(undefined);
    setCopyFailed(false);
    return () => request === copySequence.current;
  }, []);
  const [reviewLease, setReviewLease] =
    useState<ReturnType<typeof captureChatOwnership>>();
  const reviewCurrent = reviewLease?.current;
  const copyRecognized = (
    text: string,
    reviewed = false,
    write?: (value: string) => void,
    all = false,
  ) => {
    const current = reviewed || write ? reviewCurrent : textCurrent;
    if (!text || !current?.()) return;
    const latest = beginCopy();
    void copySensitiveText(text, t("settings.confirmCopyPrompt"), write)
      .then((copied) => {
        if (!copied || !current() || !latest()) return;
        setCopyFailed(false);
        setReceipt({
          action: reviewed
            ? "files.copyReview"
            : all
              ? "files.copyAllText"
              : "files.copySelected",
        });
        if (reviewed && draft.current === text) {
          acknowledged.current = text;
          unsaved.current = false;
        }
      })
      .catch(() => {
        if (current() && latest()) copyError();
      });
  };
  const showMenu = useCallback((trigger: HTMLElement) => {
    const surface = surfaceRef.current;
    if (!surface) return;
    menuFocus.current = trigger;
    const box = trigger.getBoundingClientRect();
    surface.dispatchEvent(
      new MouseEvent("contextmenu", {
        bubbles: true,
        cancelable: true,
        clientX: box.left,
        clientY: box.bottom,
      }),
    );
  }, []);
  const reviewRef = useRef<HTMLButtonElement>(null);
  const restorePanelFocus = useRef<"qr" | "review" | "menu" | null>(null);
  const panelFromMenu = useRef(false);
  const panelTrigger = useRef<HTMLElement | null>(null);
  const draft = useRef<string | undefined>(undefined);
  const [reviewValue, setReviewValue] = useState("");

  const openReview = (fromMenu: boolean) => {
    if (!reviewLease) setReviewLease(captureChatOwnership());
    else if (!reviewLease.current()) return;
    window.getSelection()?.removeAllRanges();
    panelFromMenu.current = fromMenu && menuFocus.current !== reviewRef.current;
    panelTrigger.current = fromMenu ? menuFocus.current : null;
    const value = draft.current ?? transcript(regions ?? []);
    acknowledged.current ??= value;
    setReviewValue(value);
    setQrImage(null);
    setReview(true);
  };
  useLayoutEffect(() => {
    const target = restorePanelFocus.current;
    if (!target || review || qrImage) return;
    restorePanelFocus.current = null;
    if (lightbox && target === "menu" && panelTrigger.current?.isConnected)
      panelTrigger.current.focus({ preventScroll: true });
    else if (lightbox)
      (target === "qr"
        ? qrRef
        : target === "review"
          ? reviewRef
          : menuRef
      ).current?.focus({ preventScroll: true });
  }, [lightbox, review, qrImage]);
  const dismissPanel = useCallback(() => {
    restorePanelFocus.current = panelFromMenu.current
      ? "menu"
      : qrImage
        ? "qr"
        : "review";
    setReview(false);
    setQrImage(null);
  }, [qrImage]);
  useLayoutEffect(() => {
    // Corrections belong to this preview and chat session. Blob URLs can
    // disappear temporarily or rotate while the same attachment is open.
    draft.current = undefined;
    acknowledged.current = undefined;
    copySequence.current++;
    const changedSession =
      priorSession.current !== null && priorSession.current !== reviewSession;
    priorSession.current = reviewSession;
    setQrImage((current) =>
      lightbox && !changedSession && current === fileConv ? current : null,
    );
    setReviewLease(undefined);
    setReceipt(undefined);
    unsaved.current = false;
    setCanCopyDraft(false);
    setCopyFailed(false);
    setReviewValue("");
    setReview(false);
  }, [lightbox, fileConv, readOnly, video, reviewSession]);
  const extractText = () => {
    setReview(false);
    setQrImage(null);
    toggle();
  };
  // The stage owns the flight. The nested surface keeps its pan/zoom transform.
  const flight = useRef<Animation | null>(null);
  const flightOrigin = useRef("");
  const returning = useRef(false);
  const fly = useCallback(
    (closing: boolean) => {
      const stage =
        surfaceRef.current?.closest<HTMLElement>("[data-image-stage]");
      const trigger = triggerRef.current;
      const previous = flight.current;
      if (
        !motionOK ||
        video ||
        !stage?.animate ||
        !trigger?.isConnected ||
        surfaceRef.current?.hasAttribute("data-zoomed")
      ) {
        previous?.cancel();
        return;
      }
      const thumbnail = trigger.querySelector("img");
      if (
        !thumbnail?.complete ||
        !thumbnail.naturalWidth ||
        thumbnail.getAttribute("aria-hidden") === "true" ||
        thumbnail.checkVisibility?.({
          opacityProperty: true,
          visibilityProperty: true,
        }) === false
      ) {
        previous?.cancel();
        return;
      }
      const source = thumbnail.getBoundingClientRect();
      const x = source.left + source.width / 2;
      const y = source.top + source.height / 2;
      if (
        !source.width ||
        !source.height ||
        x <= 0 ||
        y <= 0 ||
        x >= innerWidth ||
        y >= innerHeight ||
        trigger.checkVisibility?.() === false
      ) {
        previous?.cancel();
        return;
      }
      for (
        let container: HTMLElement | null = trigger;
        container;
        container = container.parentElement
      ) {
        const style = getComputedStyle(container);
        if (style.overflowX === "visible" && style.overflowY === "visible")
          continue;
        const clip = container.getBoundingClientRect();
        if (
          (style.overflowX !== "visible" &&
            (x < clip.left || x > clip.right)) ||
          (style.overflowY !== "visible" && (y < clip.top || y > clip.bottom))
        ) {
          previous?.cancel();
          return;
        }
      }
      const locationKey = [
        x,
        y,
        source.width,
        source.height,
        stage.clientWidth,
        stage.clientHeight,
      ].join("/");
      if (
        previous?.playState === "running" &&
        (previous.effect as KeyframeEffect)?.target === stage
      ) {
        if (flightOrigin.current !== locationKey) {
          previous.cancel();
          return;
        }
        if (returning.current !== closing) {
          returning.current = closing;
          previous.updatePlaybackRate(closing ? -1.5 : 1);
        }
        return;
      }
      previous?.cancel();
      const bounds = stage.getBoundingClientRect();
      if (!bounds.width || !bounds.height) return;
      const dx = x - bounds.left - bounds.width / 2;
      const dy = y - bounds.top - bounds.height / 2;
      // Small originals keep their natural size inside the stage.
      const original = imageRef.current;
      const placeholder =
        stage.querySelector<HTMLElement>("[data-preview-fit]");
      const ratio = Math.min(
        (placeholder?.clientWidth || bounds.width) / thumbnail.naturalWidth,
        (placeholder?.clientHeight || bounds.height) / thumbnail.naturalHeight,
      );
      const fittedWidth = placeholder
        ? thumbnail.naturalWidth * ratio
        : original?.clientWidth;
      const fittedHeight = placeholder
        ? thumbnail.naturalHeight * ratio
        : original?.clientHeight;
      if (!fittedWidth || !fittedHeight) return;
      const scale = Math.min(
        1,
        Math.max(source.width / fittedWidth, source.height / fittedHeight),
      );
      const origin = {
        transform: `translate(${dx}px, ${dy}px) scale(${scale})`,
      };
      const full = { transform: "none" };
      const animation = stage.animate([origin, full], {
        duration: 220,
        easing: "cubic-bezier(0.22,1,0.36,1)",
        fill: "backwards",
      });
      if (closing) {
        animation.currentTime = 220;
        animation.playbackRate = -1.5;
      }
      returning.current = closing;
      flightOrigin.current = locationKey;
      flight.current = animation;
    },
    [motionOK, video],
  );
  const wasOpen = useRef(false);
  useLayoutEffect(() => {
    if (!motionOK) flight.current?.cancel();
    else if (lightbox && !wasOpen.current) fly(false);
    wasOpen.current = lightbox;
  }, [lightbox, fly, motionOK]);
  const closeLightbox = useCallback(() => {
    if (unsaved.current && !window.confirm(t("files.discardReview")))
      return false;
    setOriginal(undefined);
    playerRef.current?.pause();
    setFailedSource(null);
    setQrImage(null);
    setMenuSelection(undefined);
    fly(true);
    close();
    const trigger = triggerRef.current;
    const row = closeRef.current?.closest<HTMLElement>('[role="article"]');
    const fallback = row?.querySelector<HTMLElement>(
      '[data-context-menu][tabindex="0"]',
    );
    (trigger?.isConnected && !trigger.disabled ? trigger : fallback)?.focus({
      preventScroll: true,
    });
    return true;
  }, [close, fly, t]);
  const recognizeQr = (fromMenu: boolean) => {
    panelFromMenu.current = fromMenu;
    panelTrigger.current = fromMenu ? menuFocus.current : null;
    if (!captureChatOwnership().current()) return;
    setReview(false);
    setQrImage(fileConv);
    open();
  };
  useLayoutEffect(() => {
    if (!lightbox) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (document.querySelector('[data-image-actions][data-state="open"]'))
        return;
      if (!video && event.key === "Escape" && (qrImage || review)) {
        event.preventDefault();
        event.stopPropagation();
        dismissPanel();
        return;
      }
      if (!video && event.key === "Tab") {
        const dialog = closeRef.current?.closest('[role="dialog"]');
        const scope = dialog?.querySelector("[data-preview-panel]") ?? dialog;
        const controls = Array.from(
          scope?.querySelectorAll<HTMLElement>(
            'button:not(:disabled):not([tabindex="-1"]),textarea:not(:disabled),a[href],input:not(:disabled),select:not(:disabled),[tabindex="0"]:not(:disabled)',
          ) ?? [],
        );
        const dismissError = dialog?.querySelector<HTMLButtonElement>(
          "[data-copy-error] button",
        );
        if (dismissError && scope !== dialog) controls.push(dismissError);
        if (controls.length) {
          event.preventDefault();
          event.stopPropagation();
          const index = controls.indexOf(document.activeElement as HTMLElement);
          const next =
            controls[
              (index === -1 && event.shiftKey
                ? controls.length - 1
                : index + (event.shiftKey ? -1 : 1) + controls.length) %
                controls.length
            ];
          focusWithoutScroll(next);
          const bar = next.closest<HTMLElement>("[data-preview-bar]");
          if (bar) {
            const bounds = bar.getBoundingClientRect();
            const control = next.getBoundingClientRect();
            if (control.left < bounds.left)
              bar.scrollLeft += control.left - bounds.left;
            else if (control.right > bounds.right)
              bar.scrollLeft += control.right - bounds.right;
          }
          if (scope && scope !== dialog && scope.contains(next)) {
            const panel = scope.getBoundingClientRect();
            const control = next.getBoundingClientRect();
            if (control.top < panel.top)
              scope.scrollTop += control.top - panel.top;
            else if (control.bottom > panel.bottom)
              scope.scrollTop += control.bottom - panel.bottom;
          }
        }
        return;
      }
      if (
        event.target instanceof Element &&
        event.target.closest("[data-preview-panel]")
      )
        return;
      if (
        !video &&
        (event.key === "ContextMenu" ||
          (event.shiftKey && event.key === "F10")) &&
        menuRef.current
      ) {
        event.preventDefault();
        showMenu(
          document.activeElement instanceof HTMLElement
            ? document.activeElement
            : menuRef.current,
        );
        return;
      }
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
      if (
        !video &&
        !qrImage &&
        !review &&
        event.metaKey &&
        event.shiftKey &&
        event.key.toLowerCase() === "e" &&
        reviewRef.current?.getAttribute("aria-keyshortcuts")
      ) {
        event.preventDefault();
        reviewRef.current.click();
        return;
      }
      if (
        !video &&
        !qrImage &&
        !review &&
        event.metaKey &&
        event.key.toLowerCase() === "a"
      ) {
        const layer = closeRef.current
          ?.closest('[role="dialog"]')
          ?.querySelector("[data-image-text]");
        if (layer) {
          event.preventDefault();
          window.getSelection()?.selectAllChildren(layer);
          return;
        }
      }
      if (event.key !== "Escape") return;

      event.preventDefault();
      event.stopPropagation();
      if (selectedImageText()) window.getSelection()?.removeAllRanges();
      else closeLightbox();
    };
    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      document.removeEventListener("keydown", onKeyDown, true);
    };
  }, [lightbox, closeLightbox, video, qrImage, review, dismissPanel, showMenu]);
  useLayoutEffect(() => {
    if (!lightbox) return;
    if (
      !closeRef.current
        ?.closest('[role="dialog"]')
        ?.contains(document.activeElement)
    )
      closeRef.current?.focus({ preventScroll: true });
    return () => {
      // WebKit's recognized text belongs to this preview, including during exit.
      window.getSelection()?.removeAllRanges();
    };
  }, [lightbox]);
  const {
    stageRef,
    view,
    dragging,
    reset,
    zoomBy,
    pan,
    stageInput,
    backdropInput,
  } = useImageViewport(lightbox && !video, imageRef, closeLightbox, flight);

  useLayoutEffect(() => {
    if (lightbox && (view.scale !== 1 || view.x || view.y || dragging))
      flight.current?.cancel();
  }, [lightbox, view.scale, view.x, view.y, dragging]);

  const copyFullImage = async () => {
    const lease = captureChatOwnership();
    if (!imageRef.current || copying || !lease.current()) return;
    setCopying(true);
    const latest = beginCopy();
    const image = imageRef.current;
    try {
      const copied = await copyImage(
        imageRef.current,
        t("settings.confirmCopyPrompt"),
        lease.current,
      );
      if (copied && latest() && lease.current() && imageRef.current === image) {
        setCopyFailed(false);
        setReceipt({ action: "files.copyImage" });
      }
    } catch {
      if (latest() && lease.current() && imageRef.current === image)
        copyError();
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
      data-preview-bar=""
      className="absolute inset-x-0 bottom-0 flex overflow-x-auto items-center gap-3 bg-gradient-to-t from-black/70 to-transparent px-5 pb-5 pt-12 text-white"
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
        disabled={saving || (!savedPath && !available)}
        onClick={() => void (savedPath ? reveal() : saveAs())}
        title={
          savedPath
            ? t("files.savedTo", { path: savedPath })
            : available
              ? t("common.save")
              : t("files.originalUnavailable")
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
      style={
        video
          ? frameStyle
          : {
              width: frame?.width,
              minWidth: "min(100%, 12rem)",
              aspectRatio: "auto",
            }
      }
      className={`${frameClass} grid grid-cols-1`}
      data-testid={testid}
    >
      {/* The reserved space and the recovery actions independently size one grid row. */}
      {!video && (
        <div
          aria-hidden="true"
          className="col-start-1 row-start-1 w-full self-start"
          style={{ aspectRatio: frameStyle?.aspectRatio ?? "4 / 3" }}
        />
      )}
      <div
        className={`col-start-1 row-start-1 flex min-w-0 items-center gap-3 ${video ? "border px-3 py-2" : "flex-col justify-center p-3 text-center [overflow-wrap:anywhere] [&>button]:max-w-full [&>button]:whitespace-normal"}`}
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
          <button ref={triggerRef} type="button" onClick={openOriginal}>
            {t("files.viewFullSize")}
          </button>
        )}
        {!readOnly && (
          <button
            type="button"
            data-testid="media-fallback-save"
            disabled={saving || (!savedPath && !available)}
            onClick={() => void (savedPath ? reveal() : saveAs())}
            title={
              savedPath
                ? t("files.savedTo", { path: savedPath })
                : available
                  ? t("common.save")
                  : t("files.originalUnavailable")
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
    </div>
  );

  // This source is presentation-only: it never enables Save, lightbox or file readiness.
  const selectedArtwork =
    selectedPreview && !imageDecoded ? (
      <img
        key={selectedPreview.url}
        src={selectedPreview.url}
        onLoad={rememberSelectedImage}
        onError={failSelectedImage}
        alt={displayName}
        draggable={false}
        data-testid="outgoing-media-preview"
        style={{
          visibility: !decodedImage || waitingForFrame ? "hidden" : "visible",
        }}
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
        {!readOnly && (
          <button type="button" onClick={retryPreview}>
            {t("contactVisibility.retry")}
          </button>
        )}
      </div>
    );
  // An image the webview couldn't decode (e.g. HEIC outside Safari).
  const unsupported = !video && (imgFailed || (previewFailed && !url));
  if (unsupported && selectedArtwork && !lightbox) {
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
        <span className="shrink-0">{t("common.loading")}</span>{" "}
        <span className="ml-1 min-w-0 truncate" title={displayName}>
          {displayName}
        </span>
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
          aria-description={displayName}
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
              <motion.div className="pointer-events-none flex h-full w-full items-center justify-center pb-20">
                {videoFallback ? (
                  <div
                    className="pointer-events-auto max-h-full max-w-md overflow-y-auto overscroll-contain space-y-4 text-center text-white [overflow-wrap:anywhere]"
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
                      ref={retryRef}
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
                      disabled={saving || !available}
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
                            maxWidth: `min(100%, calc((100dvh - 8rem) * ${videoWidth / videoHeight}))`,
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
              receiving:
                !!status && status.done > 0 && status.done < status.total,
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
    if (!failed) pan(0, 0);
  };
  const originalFailed =
    originalUnavailable || (original?.url === fullUrl && original.failed);
  const originalReady =
    !!fullUrl &&
    !originalFailed &&
    (original?.url === fullUrl || (fullUrl === url && imageReady));

  return (
    <>
      {unsupported ? (
        unpreviewable(
          imgFailed ? "files.imageUnsupported" : "files.unavailable",
          "file-image-unsupported",
        )
      ) : (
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
                  aria-description={displayName}
                  disabled={!imageReady}
                  className="block h-full w-full rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                >
                  {inlineImage}
                </button>
              )}
          {preparingImage}
        </div>
      )}
      <AnimatePresence
        onExitComplete={() => {
          flight.current?.cancel();
          flight.current = null;
        }}
      >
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
              if (
                (event.target instanceof Element &&
                  event.target.closest("[data-preview-panel]")) ||
                !event.currentTarget.contains(event.target as Node)
              )
                return;
              if (
                !event.ctrlKey &&
                !event.metaKey &&
                !event.altKey &&
                ["+", "=", "-", "0"].includes(event.key)
              ) {
                event.preventDefault();
                if (event.key === "0") reset();
                else zoomBy(event.key === "-" ? 0.8 : 1.25);
              }
              if (
                view.scale > 1 &&
                !event.shiftKey &&
                !event.altKey &&
                !event.metaKey &&
                !event.ctrlKey
              ) {
                const delta: Record<string, [number, number]> = {
                  ArrowLeft: [64, 0],
                  ArrowRight: [-64, 0],
                  ArrowUp: [0, 64],
                  ArrowDown: [0, -64],
                };
                if (delta[event.key]) {
                  event.preventDefault();
                  pan(...delta[event.key]);
                }
              }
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
            {qrImage === fileConv && (
              <ImageQrResult
                key={fileConv}
                url={qrUrl}
                unavailable={!qrUrl && originalUnavailable}
                onClose={dismissPanel}
                onOpenChat={closeLightbox}
              />
            )}
            <div
              tabIndex={-1}
              ref={stageRef}
              data-image-stage=""
              className="absolute outline-none inset-x-6 bottom-24 top-16 flex items-center justify-center overflow-hidden"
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
                  setMenuSelection(
                    open ? imageMenuSelection(surfaceRef.current) : undefined,
                  );
                }}
              >
                <ContextMenuTrigger
                  asChild
                  onContextMenu={(event) => event.stopPropagation()}
                >
                  <div
                    ref={surfaceRef}
                    data-testid="image-transform"
                    data-zoomed={
                      view.scale !== 1 || view.x || view.y ? "" : undefined
                    }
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
                        data-preview-fit=""
                        className="absolute inset-0 m-auto bg-contain bg-center bg-no-repeat"
                        style={{
                          backgroundImage: `url("${url}")`,
                          maxWidth:
                            (suppliedFrame && imageDimensions?.[0]) ||
                            decodedDimensions?.[0],
                          maxHeight:
                            (suppliedFrame && imageDimensions?.[1]) ||
                            decodedDimensions?.[1],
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
                        className="pointer-events-auto max-h-full max-w-full rounded-lg object-contain select-none"
                      />
                    )}
                    {!!regions?.length && textCurrent && !qrImage && (
                      <ImageTextResult
                        imageRef={imageRef}
                        regions={regions}
                        current={textCurrent}
                        highlight={highlight}
                        menuMarks={menuSelection?.marks}
                        onError={copyError}
                        onCopied={copiedSelection}
                        onCopyStart={beginCopy}
                      />
                    )}
                  </div>
                </ContextMenuTrigger>
                <ContextMenuContent
                  data-image-actions=""
                  className="z-[60]"
                  onCloseAutoFocus={(event) => {
                    event.preventDefault();
                    const target = menuFocus.current ?? closeRef.current;
                    menuFocus.current = null;
                    if (
                      !closeRef.current
                        ?.closest('[role="dialog"]')
                        ?.querySelector("textarea,section")
                    )
                      target?.focus({ preventScroll: true });
                  }}
                  onClick={(event) => event.stopPropagation()}
                >
                  {nativeImageText && !!regions?.length && (
                    <>
                      {menuSelection && (
                        <ContextMenuItem
                          onSelect={() => copyRecognized(menuSelection.text)}
                        >
                          <Copy className="h-4 w-4" />
                          {t("files.copySelected")}
                          <span className="ml-auto pl-4 text-xs opacity-70">
                            ⌘C
                          </span>
                        </ContextMenuItem>
                      )}
                      <ContextMenuItem onSelect={() => openReview(true)}>
                        <FileText className="h-4 w-4" />
                        {t("files.reviewText")}
                      </ContextMenuItem>
                      {canCopyDraft && (
                        <ContextMenuItem
                          onSelect={() =>
                            copyRecognized(draft.current ?? "", true)
                          }
                        >
                          <ClipboardCopy className="h-4 w-4" />
                          {t("files.copyReview")}
                        </ContextMenuItem>
                      )}
                      <ContextMenuItem
                        onSelect={() =>
                          copyRecognized(
                            transcript(regions),
                            false,
                            undefined,
                            true,
                          )
                        }
                      >
                        <ClipboardCopy className="h-4 w-4" />
                        {t("files.copyAllText")}
                      </ContextMenuItem>
                      <ContextMenuSeparator />
                    </>
                  )}
                  <ContextMenuItem onSelect={() => recognizeQr(true)}>
                    <QrCode className="h-4 w-4" />
                    {t("files.recognizeQr")}
                  </ContextMenuItem>
                  {canCopyImage() && (
                    <ContextMenuItem
                      disabled={copying || !originalReady}
                      onSelect={() => void copyFullImage()}
                    >
                      <Copy className="h-4 w-4" />
                      {t("files.copyImage")}
                    </ContextMenuItem>
                  )}
                  <ContextMenuItem
                    disabled={saving || !available}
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
              data-preview-bar=""
              aria-label={t("files.imageActions")}
              className="absolute top-3 left-1/2 max-w-[calc(100vw-5rem)] overflow-x-auto [&>button]:shrink-0 flex -translate-x-1/2 items-center rounded-xl bg-black/75 p-1 text-white shadow-lg ring-1 ring-white/15 backdrop-blur-md max-[480px]:left-2 max-[480px]:translate-x-0"
              onClick={(event) => event.stopPropagation()}
            >
              {(
                [
                  ["zoomOut", ZoomOut, () => zoomBy(0.8), view.scale <= 1],
                  ["fitToWindow", Maximize, reset, false],
                  ["zoomIn", ZoomIn, () => zoomBy(1.25), view.scale >= 8],
                  [
                    "recognizeQr",
                    QrCode,
                    () => recognizeQr(false),
                    qrImage === fileConv,
                  ],
                ] as const
              ).map(([label, Icon, action, disabled]) => (
                <button
                  key={label}
                  ref={label === "recognizeQr" ? qrRef : undefined}
                  type="button"
                  aria-label={t(`files.${label}`)}
                  title={t(`files.${label}`)}
                  disabled={disabled}
                  onClick={action}
                  className="flex h-10 w-10 max-[400px]:w-8 items-center justify-center rounded-lg hover:bg-white/20 disabled:opacity-40 focus-visible:outline-2 focus-visible:outline-white"
                >
                  <Icon className="h-4 w-4" />
                </button>
              ))}
              {nativeImageText && (
                <button
                  type="button"
                  aria-label={
                    !textSource
                      ? t("files.extractText") +
                        " · " +
                        t(
                          originalUnavailable || originalFailed
                            ? "files.originalUnavailable"
                            : "common.loading",
                        )
                      : regions !== undefined && !regions?.length
                        ? t("files.extractText") + " · " + t("common.retry")
                        : regions?.length
                          ? t("files.highlightText")
                          : t("files.recognizingText")
                  }
                  aria-describedby={
                    textSource && !review && !qrImage
                      ? recognitionStatus
                      : undefined
                  }
                  aria-pressed={regions?.length ? highlight : undefined}
                  aria-disabled={!textSource || regions === undefined}
                  disabled={!textSource || regions === undefined}
                  title={
                    !textSource
                      ? t(
                          originalUnavailable || originalFailed
                            ? "files.originalUnavailable"
                            : "common.loading",
                        )
                      : regions === null
                        ? t("files.textRecognitionFailed") +
                          " · " +
                          t("common.retry")
                        : regions === undefined
                          ? t("files.recognizingText")
                          : regions.length
                            ? t("files.highlightText")
                            : t("files.noTextFound") + " · " + t("common.retry")
                  }
                  onClick={() => {
                    if (regions !== undefined) {
                      if (!regions?.length)
                        reviewRef.current?.focus({ preventScroll: true });
                      extractText();
                    }
                  }}
                  className="flex h-10 w-10 max-[400px]:w-8 items-center justify-center rounded-lg hover:bg-white/20 disabled:opacity-40 aria-pressed:bg-white/25 focus-visible:outline-2 focus-visible:outline-white"
                >
                  {textSource && regions === undefined ? (
                    <LoaderCircle className="h-4 w-4 motion-safe:animate-spin" />
                  ) : (
                    <ScanText className="h-4 w-4" />
                  )}
                </button>
              )}
              <button
                type="button"
                ref={menuRef}
                aria-haspopup="menu"
                title={t("meshDrive.moreActions")}
                aria-label={t("meshDrive.moreActions")}
                onMouseDown={(e) => e.preventDefault()}
                onClick={(e) => showMenu(e.currentTarget)}
                className="flex h-10 w-10 max-[400px]:w-8 items-center justify-center rounded-lg hover:bg-white/20 focus-visible:outline-2"
              >
                <Ellipsis className="h-4 w-4" />
              </button>
              <span
                className="flex min-w-12 items-center justify-center text-xs tabular-nums"
                aria-live="polite"
              >
                {Math.round(view.scale * 100)}%
              </span>
            </div>
            {receipt && (
              <div
                role="status"
                className="pointer-events-none absolute z-20 top-16 max-w-[90vw] rounded-lg bg-black/80 px-3 py-2 text-sm text-white"
              >
                {t(receipt.action)} · {t("common.copied")}
              </div>
            )}
            {copyFailed && (
              <div
                data-copy-error=""
                role="alert"
                className="absolute z-20 top-16 max-w-[90vw] rounded-lg bg-popover px-3 py-2 text-sm text-popover-foreground shadow-lg"
              >
                {t("common.copyFailed")}{" "}
                <button
                  type="button"
                  className="underline"
                  onClick={(event) => {
                    const dialog =
                      event.currentTarget.closest('[role="dialog"]');
                    const target =
                      dialog?.querySelector<HTMLElement>(
                        "[data-preview-panel] textarea:not(:disabled)",
                      ) ??
                      dialog?.querySelector<HTMLElement>(
                        "[data-preview-panel] button:not(:disabled)",
                      );
                    setCopyFailed(false);
                    (target ?? closeRef.current)?.focus({
                      preventScroll: true,
                    });
                  }}
                >
                  {t("common.close")}
                </button>
              </div>
            )}
            {(textSource || reviewCurrent?.()) && !qrImage && (
              <div className="absolute z-10 bottom-14 inset-x-2 flex justify-center">
                {review && reviewCurrent?.() ? (
                  <section
                    data-preview-panel=""
                    className="max-h-[calc(100dvh-8rem)] overflow-auto w-full max-w-lg rounded-xl border bg-popover p-3 text-popover-foreground shadow-lg"
                  >
                    <div className="mb-2 flex flex-wrap items-center justify-between gap-2 text-sm">
                      <span className="flex-1 min-w-40">
                        {t(
                          temporaryReveal
                            ? "files.temporaryReviewHint"
                            : "files.reviewHint",
                        )}
                      </span>
                      <button
                        type="button"
                        className="font-medium underline disabled:opacity-45"
                        disabled={!reviewValue.trim()}
                        onClick={() => copyRecognized(reviewValue, true)}
                      >
                        {t("files.copyReview")}
                      </button>
                      <button type="button" onClick={dismissPanel}>
                        {t("common.close")}
                      </button>
                    </div>
                    <textarea
                      ref={focusWithoutScroll}
                      autoComplete="off"
                      autoCorrect="off"
                      autoCapitalize="off"
                      maxLength={270336}
                      onCut={(e) => e.preventDefault()}
                      onDrop={(e) => e.preventDefault()}
                      spellCheck={false}
                      aria-label={t("files.reviewText")}
                      className="selectable h-32 max-h-[34vh] w-full resize-none rounded border bg-background p-2 text-sm"
                      readOnly={temporaryReveal}
                      value={reviewValue}
                      onChange={(e) => {
                        // A pending clipboard write belongs to the previous revision.
                        copySequence.current++;
                        setReceipt(undefined);
                        draft.current = e.currentTarget.value;
                        setReviewValue(draft.current);
                        unsaved.current =
                          draft.current !== acknowledged.current;
                        setCanCopyDraft(!!draft.current);
                      }}
                      onContextMenu={(e) => e.preventDefault()}
                      onDragStart={(e) => e.preventDefault()}
                      onCopy={(event) => {
                        event.preventDefault();
                        event.stopPropagation();
                        const { value, selectionStart, selectionEnd } =
                          event.currentTarget;
                        if (!reviewCurrent() || selectionStart === selectionEnd)
                          return;
                        copyRecognized(
                          value.slice(selectionStart, selectionEnd),
                          selectionStart === 0 && selectionEnd === value.length,
                          (text) =>
                            event.clipboardData.setData("text/plain", text),
                        );
                      }}
                    />
                  </section>
                ) : (
                  <div
                    role="status"
                    className="flex flex-wrap justify-center max-h-[30vh] overflow-auto items-center gap-3 rounded-lg bg-black/75 px-3 py-1.5 text-xs text-white/90"
                  >
                    <span id={recognitionStatus}>
                      {!textSource
                        ? t("files.originalUnavailable")
                        : regions === undefined
                          ? t("files.recognizingText")
                          : regions === null
                            ? t("files.textRecognitionFailed")
                            : !regions.length
                              ? t("files.noTextFound")
                              : t("files.imageTextHint")}
                    </span>
                    {!regions?.length && reviewCurrent?.() && (
                      <button
                        type="button"
                        ref={reviewRef}
                        aria-keyshortcuts="Meta+Shift+E"
                        onClick={() => openReview(false)}
                        className="underline"
                      >
                        {t("files.reviewText")}
                      </button>
                    )}
                    {textSource && (regions !== undefined || retrying) && (
                      <button
                        aria-label={
                          !regions?.length
                            ? t("files.extractText") + " · " + t("common.retry")
                            : undefined
                        }
                        aria-disabled={regions === undefined}
                        type="button"
                        ref={
                          regions?.length || !reviewCurrent?.()
                            ? reviewRef
                            : undefined
                        }
                        aria-describedby={recognitionStatus}
                        aria-keyshortcuts={
                          regions?.length ? "Meta+Shift+E" : undefined
                        }
                        tabIndex={regions === undefined ? -1 : 0}
                        className="shrink-0 font-medium text-white underline underline-offset-2 aria-disabled:opacity-60"
                        onClick={() =>
                          regions === undefined
                            ? undefined
                            : regions?.length
                              ? openReview(false)
                              : extractText()
                        }
                      >
                        {regions?.length
                          ? t("files.reviewText") + " ⌘⇧E"
                          : t("common.retry")}
                      </button>
                    )}
                  </div>
                )}
              </div>
            )}
            {detailBar}
          </motion.div>
        )}
      </AnimatePresence>
    </>
  );
}
