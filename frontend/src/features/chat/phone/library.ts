import { VIDEO_BYTES, VIDEO_SECONDS } from "../attachments/mediaRecording";
import {
  MAX_THUMB,
  PHOTO_BYTES,
  matches,
  type Format,
  type Preview,
} from "./transfer";
export type Item = { blob: Blob; format: Format };
export type Entry = { file: File; preview: Preview };

type Source = HTMLVideoElement | HTMLImageElement;
function raster(source: Source, limit: number) {
  const [w, h] =
    source instanceof HTMLVideoElement
      ? [source.videoWidth, source.videoHeight]
      : [source.naturalWidth, source.naturalHeight];
  if (!w || !h || w * h > 64_000_000) throw Error();
  const canvas = document.createElement("canvas");
  const scale = Math.min(1, limit / Math.max(w, h));
  canvas.width = Math.max(1, Math.round(w * scale));
  canvas.height = Math.max(1, Math.round(h * scale));
  const ctx = canvas.getContext("2d")!;
  ctx.fillStyle = "white";
  ctx.fillRect(0, 0, canvas.width, canvas.height);
  ctx.drawImage(source, 0, 0, canvas.width, canvas.height);
  return canvas;
}
export async function photo(source: Source): Promise<Item> {
  const canvas = raster(source, 4096);
  const blob = await new Promise<Blob | null>((done) =>
    canvas.toBlob(done, "image/jpeg", 0.91),
  );
  if (!blob || blob.size > PHOTO_BYTES) throw Error();
  return { blob, format: "jpg" };
}
function thumb(source: Source) {
  for (const size of [128, 88, 56]) {
    const data = raster(source, size).toDataURL("image/jpeg", 0.65);
    if (data.length <= MAX_THUMB) return data;
  }
  throw Error();
}
async function withImage<T>(file: File, read: (source: HTMLImageElement) => T) {
  const url = URL.createObjectURL(file);
  try {
    const image = new Image();
    image.src = url;
    await image.decode();
    return await read(image);
  } finally {
    URL.revokeObjectURL(url);
  }
}
export async function inspect(
  file: File,
  allowVideo: boolean,
  signal: AbortSignal,
): Promise<Entry> {
  if (!file.size || signal.aborted) throw Error();
  if (
    /^image\/(jpeg|png|heic|heif|webp|gif|avif)$/.test(file.type) &&
    file.size <= PHOTO_BYTES
  )
    return {
      file,
      preview: { video: false, thumb: await withImage(file, thumb) },
    };
  if (
    !allowVideo ||
    file.size > VIDEO_BYTES ||
    !/^video\/(mp4|webm|quicktime)$/.test(file.type)
  )
    throw Error();
  const media = document.createElement("video");
  const url = URL.createObjectURL(file);
  try {
    media.muted = true;
    media.playsInline = true;
    await new Promise<void>((resolve, reject) => {
      const stop = () => {
        clearTimeout(timeout);
        signal.removeEventListener("abort", stop);
        reject(Error());
      };
      const timeout = setTimeout(stop, 15000);
      signal.addEventListener("abort", stop, { once: true });
      media.onloadeddata = () => {
        clearTimeout(timeout);
        signal.removeEventListener("abort", stop);
        resolve();
      };
      media.onerror = stop;
      media.preload = "auto";
      media.src = url;
    });
    if (!(media.duration > 0 && media.duration <= VIDEO_SECONDS)) throw Error();
    return { file, preview: { video: true, thumb: thumb(media) } };
  } finally {
    media.onerror = null;
    media.onloadeddata = null;
    media.removeAttribute("src");
    media.load();
    URL.revokeObjectURL(url);
  }
}
// Keep only file handles and tiny previews while the user decides. Convert a
// single selected photo at a time, after authorization.
export async function materialize(
  file: File,
  original: boolean,
): Promise<Item> {
  if (file.type.startsWith("image/")) {
    if (original && (file.type === "image/jpeg" || file.type === "image/png")) {
      const format = file.type === "image/jpeg" ? "jpg" : "png";
      const bytes = new Uint8Array(await file.arrayBuffer());
      if (!matches(bytes, format)) throw Error("Invalid original");
      return { blob: file, format };
    }
    return withImage(file, photo);
  }
  const head = new Uint8Array(await file.slice(0, 12).arrayBuffer());
  const format = matches(head, "mov")
    ? "mov"
    : file.type === "video/webm"
      ? "webm"
      : "mp4";
  if (!matches(head, format)) throw Error();
  return { blob: file, format };
}
