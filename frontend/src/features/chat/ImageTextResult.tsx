import { memo, useLayoutEffect, useRef, type RefObject } from "react";
import { useTranslation } from "react-i18next";
import { selectedImageText, transcript } from "./useImageText";
import type { ReadingRegion } from "./useImageText";
import { copySensitiveText } from "@/lib/sensitiveClipboard";

type ImageRef = RefObject<HTMLImageElement | null>;

export const ImageTextResult = memo(function ImageTextResult({
  imageRef,
  regions,
  highlight,
  menuMarks,
  onError,
  onCopied,
  onCopyStart,
  current,
}: {
  imageRef: ImageRef;
  regions: ReadingRegion[];
  highlight: boolean;
  menuMarks?: React.CSSProperties[];
  onError: () => void;
  onCopied: (all: boolean) => void;
  onCopyStart: () => () => boolean;
  current: () => boolean;
}) {
  const { t } = useTranslation();
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const layer = ref.current;
    const image = imageRef.current;
    if (!layer || !image) return;
    // Measure once at a fixed font size. Zoom and pan transform the entire stage.
    const spans = Array.from(layer.querySelectorAll("span"));
    const widths = spans.map((span) => span.offsetWidth || 1);
    const fit = () => {
      const { offsetWidth: w, offsetHeight: h } = image;
      layer.style.width = w + "px";
      layer.style.height = h + "px";
      spans.forEach((span, i) => {
        const [, , width, height] = regions[i].bounds;
        span.style.transform =
          "scale(" + (width * w) / widths[i] + "," + (height * h) / 32 + ")";
      });
    };
    fit();
    const observer = new ResizeObserver(fit);
    observer.observe(image);
    return () => {
      observer.disconnect();
      const selection = window.getSelection();
      if (layer.contains(selection?.anchorNode ?? null))
        selection?.removeAllRanges();
    };
  }, [imageRef, regions]);
  useLayoutEffect(() => {
    const layer = ref.current;
    const copy = (event: ClipboardEvent) => {
      const selection = window.getSelection();
      if (
        !layer?.contains(selection?.anchorNode ?? null) &&
        !layer?.contains(selection?.focusNode ?? null)
      )
        return;
      event.preventDefault();
      event.stopPropagation();
      const range = selection?.rangeCount ? selection.getRangeAt(0) : undefined;
      const all =
        !!layer &&
        range?.startContainer === layer &&
        range.startOffset === 0 &&
        range.endContainer === layer &&
        range.endOffset === layer.childNodes.length;
      const text = all ? transcript(regions) : selectedImageText();
      if (!text || !current()) return;
      const latest = onCopyStart();
      void copySensitiveText(text, t("settings.confirmCopyPrompt"), (value) => {
        if (!event.clipboardData) throw new Error("Clipboard unavailable");
        event.clipboardData.setData("text/plain", value);
      })
        .then((copied) => {
          if (copied && current() && latest()) onCopied(all);
        })
        .catch(() => {
          if (current() && latest()) onError();
        });
    };
    document.addEventListener("copy", copy, true);
    return () => document.removeEventListener("copy", copy, true);
  }, [t, onError, onCopied, onCopyStart, current, regions]);
  return (
    <div
      ref={ref}
      data-image-text=""
      className="pointer-events-none absolute selectable"
      onDragStart={(event) => event.preventDefault()}
    >
      {menuMarks?.map((style, i) => (
        <i
          key={i}
          aria-hidden="true"
          className="pointer-events-none absolute bg-sky-400/50"
          style={style}
        />
      ))}
      {regions.map(({ text, cell, bounds: [left, top] }, i) => (
        <span
          key={i}
          data-cell={cell || undefined}
          className="pointer-events-auto absolute origin-top-left cursor-text whitespace-pre text-transparent selection:bg-sky-400/50 selection:text-transparent"
          style={{
            left: left * 100 + "%",
            top: top * 100 + "%",
            fontSize: 32,
            lineHeight: "32px",
            backgroundColor: highlight ? "rgb(245 181 43 / 0.17)" : undefined,
          }}
        >
          {text}
        </span>
      ))}
    </div>
  );
});
