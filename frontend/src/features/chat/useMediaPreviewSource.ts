import { useCallback, useEffect, useState } from "react";
import { useSavedDownloadPath } from "@/lib/savedDownloads";
import { useFileStatus } from "@/store/fileAvailability";
import { isVideo } from "@/lib/mediaTypes";
import {
  cachedVideoPoster,
  blobMime,
  useFileObjectUrl,
  withinInlineCap,
} from "./mediaFile";

/** Own read admission, fallback and activation retry for one attachment. */
export function useMediaPreviewSource(
  fileConv: string,
  name: string,
  size: number,
  mime: string | undefined,
  onOriginalError: (error: unknown) => void,
) {
  const savedPath = useSavedDownloadPath(fileConv);
  const status = useFileStatus(savedPath ? undefined : fileConv);
  const available = !!fileConv && (!!savedPath || !!status?.ready);
  const withinCap = withinInlineCap(name, size);
  const [explicitOriginal, setExplicitOriginal] = useState<string | null>(null);
  const boundedPreview = /\.(png|jpe?g)$/i.test(name);
  const [lightbox, setLightbox] = useState(false);
  const [originalReadFailure, setOriginalReadFailure] = useState<string | null>(
    null,
  );
  const [previewRetry, setPreviewRetry] = useState(0);
  const [previewFailure, setPreviewFailure] = useState<string | null>(null);
  const cachedPoster =
    available && withinCap && isVideo(name)
      ? cachedVideoPoster(fileConv)
      : undefined;
  const previewUrl = useFileObjectUrl(
    fileConv,
    available && withinCap && (!cachedPoster || lightbox),
    blobMime(name, mime),
    {
      reuse: true,
      preview: boundedPreview,
      retryKey: previewRetry,
      onReadError: () => setPreviewFailure(fileConv),
    },
  );
  const originalUrl = useFileObjectUrl(
    fileConv,
    lightbox && available && boundedPreview,
    blobMime(name, mime),
    {
      reuse: true,
      onReadError: (error) => {
        setOriginalReadFailure(fileConv);
        if (explicitOriginal !== fileConv) return;
        setExplicitOriginal(null);
        setLightbox(false);
        onOriginalError(error);
      },
    },
  );
  const url =
    boundedPreview && explicitOriginal === fileConv && lightbox
      ? originalUrl
      : previewUrl;
  const fullUrl = boundedPreview ? originalUrl : url;
  useEffect(() => {
    if (!boundedPreview || previewFailure !== fileConv || previewUrl) return;
    const retry = () => setPreviewRetry((value) => value + 1);
    window.addEventListener("focus", retry);
    return () => window.removeEventListener("focus", retry);
  }, [boundedPreview, previewFailure, previewUrl, fileConv]);
  const close = useCallback(() => {
    setExplicitOriginal(null);
    setLightbox(false);
  }, []);

  return {
    cachedPoster,
    savedPath,
    status,
    available,
    withinCap,
    boundedPreview,
    lightbox,
    url,
    fullUrl,
    originalUnavailable: !fullUrl && originalReadFailure === fileConv,
    qrUrl: fullUrl ?? (originalReadFailure === fileConv ? previewUrl : null),
    previewFailed: previewFailure === fileConv,
    retryPreview: () => {
      setPreviewFailure(null);
      setPreviewRetry((value) => value + 1);
    },
    open: () => {
      if (!lightbox) setOriginalReadFailure(null);
      setLightbox(true);
    },
    openOriginal: () => {
      setOriginalReadFailure(null);
      setExplicitOriginal(fileConv);
      setLightbox(true);
    },
    close,
  };
}
