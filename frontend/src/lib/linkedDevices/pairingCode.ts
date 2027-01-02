import { canPreviewStaticImage, imageDimensions } from "@/lib/imageDimensions";

/** Preserve the desktop code format. A browser invitation is never a code. */
export function pairingCode(value: string) {
  const compact = value.replace(/\s+/g, "");
  return /^[a-f0-9]{32}$/i.test(compact) ? compact : null;
}

// Bound the encoded file and its raster before asking the browser to decode it.
export async function pairingPixels(file: File, signal: AbortSignal) {
  if (
    file.size > 4 * 1024 * 1024 ||
    !["image/png", "image/jpeg"].includes(file.type)
  )
    return;
  const bytes = new Uint8Array(await file.arrayBuffer());
  if (signal.aborted || !canPreviewStaticImage(bytes, file.type)) return;
  const size = imageDimensions(bytes, file.type);
  if (!size || Math.max(size.width, size.height) > 4096) return;

  const bitmap = await createImageBitmap(file);
  const canvas = document.createElement("canvas");
  try {
    if (signal.aborted) return;
    const edge = Math.max(bitmap.width, bitmap.height);
    if (edge > 4096 || Math.min(bitmap.width, bitmap.height) < 100) return;
    const scale = Math.min(1, 1200 / edge);
    canvas.width = Math.round(bitmap.width * scale);
    canvas.height = Math.round(bitmap.height * scale);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.fillStyle = "#fff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);
    ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    return ctx.getImageData(0, 0, canvas.width, canvas.height);
  } finally {
    bitmap.close();
    canvas.width = canvas.height = 0;
  }
}
