import { useLayoutEffect, useState, type RefObject } from "react";
import { chat } from "@/lib/api";
import type { ImageTextRegion } from "@/lib/api/chat";
import { captureChatOwnership } from "@/store/chat";

async function encode(image: HTMLImageElement) {
  const { naturalWidth: w, naturalHeight: h } = image;
  const scale = Math.min(
    1,
    Math.sqrt(4_000_000 / (w * h)),
    2560 / Math.max(w, h),
  );
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.floor(w * scale));
  canvas.height = Math.max(1, Math.floor(h * scale));
  try {
    const context = canvas.getContext("2d");
    if (!context) throw new Error("Canvas unavailable");
    context.drawImage(image, 0, 0, canvas.width, canvas.height);
    const blob = await new Promise<Blob | null>((resolve) =>
      canvas.toBlob(resolve, "image/png"),
    );
    if (!blob || blob.size > 8 * 1024 * 1024)
      throw new Error("Invalid image export");
    return await new Promise<string>((resolve, reject) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result).split(",")[1]);
      reader.onerror = () => reject(reader.error);
      reader.readAsDataURL(blob);
    });
  } finally {
    canvas.width = canvas.height = 0;
  }
}

// Only the current preview may proceed after the previous native worker settles.
// Wait before allocating any pixel buffers. Retired previews remove their listener.
const slot = new EventTarget();
let busy = false;
export function useImageText(
  source: string | null,
  imageRef: RefObject<HTMLImageElement | null>,
) {
  const [result, setResult] = useState<{
    source: string;
    current: () => boolean;
    regions: ReadingRegion[] | null;
  }>();
  const [attempt, retry] = useState<{ source: string | null }>();
  const [highlight, setHighlight] = useState(false);
  useLayoutEffect(() => {
    setResult(undefined);
    setHighlight(false);
    if (!source) return;
    const lease = captureChatOwnership();
    const owner = lease.owner;
    if (!owner) return;
    let active = true;
    const current = () => active && lease.current();
    async function run() {
      if (!current() || !source || !owner) return;
      if (busy) {
        slot.addEventListener("free", run, { once: true });
        return;
      }
      const image = imageRef.current;
      if (!image?.naturalWidth || !image.naturalHeight) return;
      busy = true;
      try {
        const png = await encode(image);
        if (!current()) return;
        const regions = await chat.imageTextRegions(owner, png);
        if (current())
          setResult({ source, current, regions: readingOrder(regions) });
      } catch {
        if (current()) setResult({ source, current, regions: null });
      } finally {
        busy = false;
        slot.dispatchEvent(new Event("free"));
      }
    }
    // Skip transient opens and allow the entrance transition to paint first.
    const timer = window.setTimeout(run, 200);
    return () => {
      active = false;
      window.clearTimeout(timer);
      slot.removeEventListener("free", run);
    };
  }, [source, imageRef, attempt]);
  const regions =
    result && result.source === source && result.current()
      ? result.regions
      : undefined;
  return {
    regions,
    current: result?.current,
    highlight,
    retrying: !!source && attempt?.source === source && regions === undefined,
    toggle: () => {
      if (regions?.length) setHighlight((value) => !value);
      else if (regions !== undefined) retry({ source });
    },
  };
}

// Vision can emit entire columns before the next cell on the first line.
export type ReadingRegion = ImageTextRegion & { cell?: boolean };
export function readingOrder(input: ImageTextRegion[]): ReadingRegion[] {
  const rows: ImageTextRegion[][] = [];
  for (const region of [...input].sort((a, b) => a.bounds[1] - b.bounds[1])) {
    const row = rows[rows.length - 1];
    if (row) {
      const [, top, , height] = row[0].bounds;
      const [, y, , h] = region.bounds;
      if (Math.min(top + height, y + h) - y >= Math.max(height, h) * 0.5) {
        row.push(region);
        continue;
      }
    }
    rows.push([region]);
  }
  // Leave multi-column prose in the recognizer's reading order. Require
  // repeated alignment of at least two cells, including a compact field.
  for (const row of rows) row.sort((a, b) => a.bounds[0] - b.bounds[0]);
  const tables = new Set<ImageTextRegion[]>();
  let previous: ImageTextRegion[] | undefined;
  for (const row of rows) {
    if (row.length < 2) continue;
    if (
      previous &&
      (row.length >= 3 || row.some((r) => r.bounds[2] < 0.2)) &&
      Math.abs(row[0].bounds[0] - previous[0].bounds[0]) < 0.04 &&
      Math.abs(row[1].bounds[0] - previous[1].bounds[0]) < 0.04
    ) {
      tables.add(row);
      tables.add(previous);
    }
    previous = row;
  }
  if (!tables.size) return input;
  // Reorder only the occupied table slots, retaining other text in place.
  const cells = new Set<ImageTextRegion>();
  const ordered: ReadingRegion[] = [];
  for (const row of rows)
    if (tables.has(row))
      row.forEach((region, i) => {
        cells.add(region);
        ordered.push(i ? { ...region, cell: true } : region);
      });
  let index = 0;
  return input.map((region) => (cells.has(region) ? ordered[index++] : region));
}
export function transcript(regions: ReadingRegion[]) {
  return regions
    .map((r, i) => (i ? (r.cell ? "\t" : "\n") : "") + r.text)
    .join("");
}

export function selectedImageText() {
  const selection = window.getSelection();
  if (!selection?.rangeCount || selection.isCollapsed) return "";
  const range = selection.getRangeAt(0);
  const node = range.commonAncestorContainer;
  const layer = (node instanceof Element ? node : node.parentElement)?.closest(
    "[data-image-text]",
  );
  if (!layer) return "";
  // Clone just the selected fragment so partial first/last words stay intact.
  if (node !== layer) return selection.toString();
  const parts = Array.from(range.cloneContents().children).filter(
    (el) => el.textContent,
  );
  return parts
    .map(
      (el, i) =>
        (i ? (el.hasAttribute("data-cell") ? "\t" : "\n") : "") +
        el.textContent,
    )
    .join("");
}

// Menu focus can hide the native selection in WebKit. Snapshot its geometry
// once in image coordinates so the overlay follows the transformed preview.
export function imageMenuSelection(surface: HTMLElement | null) {
  const text = selectedImageText();
  const layer = surface?.querySelector("[data-image-text]");
  if (!text || !layer) return;
  const range = window.getSelection()!.getRangeAt(0);
  if (!layer.contains(range.commonAncestorContainer)) return;
  const box = layer.getBoundingClientRect();
  const marks =
    box.width && box.height
      ? Array.from(range.getClientRects())
          .filter((r) => r.width && r.height)
          .map((r) => ({
            left: ((r.left - box.left) / box.width) * 100 + "%",
            top: ((r.top - box.top) / box.height) * 100 + "%",
            width: (r.width / box.width) * 100 + "%",
            height: (r.height / box.height) * 100 + "%",
          }))
      : [];
  return { text, marks };
}
