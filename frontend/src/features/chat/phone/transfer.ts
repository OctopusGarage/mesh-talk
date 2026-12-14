import { imageDimensions } from "../../../lib/imageDimensions";
import { VIDEO_BYTES } from "../attachments/mediaRecording";
export const PHOTO_BYTES = 16 * 1024 * 1024;
export const CHUNK = 16384;
export const WINDOW = 16 * CHUNK;
export type Format = "jpg" | "png" | "mov" | "mp4" | "webm";
export const MAX_ITEMS = 12;
export const MAX_THUMB = 4096;
export type Preview = { thumb: string; video: boolean; original?: boolean };
export function validOrder(order: unknown, count: number): order is number[] {
  return (
    Array.isArray(order) &&
    order.length <= count &&
    new Set(order).size === order.length &&
    order.every((i) => Number.isInteger(i) && i >= 0 && i < count)
  );
}
function validThumb(value: unknown) {
  if (
    typeof value !== "string" ||
    value.length > MAX_THUMB ||
    !value.startsWith("data:image/jpeg;base64,")
  )
    return false;
  const bytes = Uint8Array.from(atob(value.slice(23)), (c) => c.charCodeAt(0));
  const size = imageDimensions(bytes, "image/jpeg");
  return (
    matches(bytes, "jpg") &&
    size &&
    size.width > 0 &&
    size.height > 0 &&
    Math.max(size.width, size.height) <= 128
  );
}
export type Review = (
  items: Preview[],
  decide: (order: number[]) => void,
) => void;

export type AcceptCapture = (
  bytes: Uint8Array,
  format: Format,
  live: () => boolean,
) => Promise<boolean>;
export function matches(bytes: Uint8Array, format: Format): boolean {
  if (format === "jpg")
    return (
      bytes[0] === 255 &&
      bytes[1] === 216 &&
      bytes[2] === 255 &&
      bytes[bytes.length - 2] === 255 &&
      bytes[bytes.length - 1] === 217
    );
  if (format === "png")
    return [137, 80, 78, 71, 13, 10, 26, 10].every((v, i) => bytes[i] === v);
  if (format === "mov")
    return (
      matches(bytes, "mp4") &&
      String.fromCharCode(...bytes.subarray(8, 12)) === "qt  "
    );
  if (format === "mp4")
    return (
      bytes.length >= 12 &&
      String.fromCharCode(...bytes.subarray(4, 8)) === "ftyp"
    );
  return (
    bytes[0] === 26 && bytes[1] === 69 && bytes[2] === 223 && bytes[3] === 163
  );
}
// One ordered channel, one in-flight item, monotonically increasing sequence.
// Credit is returned only after a bounded window reaches the desktop.
export function receiver(
  allowVideo: boolean,
  accept: AcceptCapture,
  reply: (message: string) => void,
  live: () => boolean,
  review?: Review,
  progress?: (current: number, total: number) => void,
) {
  let waiting = false;
  let requested:
    { order: number[]; items: Preview[]; cursor: number } | undefined;

  let next = 1;
  let partial:
    | { data: Uint8Array<ArrayBuffer>; format: Format; offset: number }
    | undefined;
  let submitting = false;
  return async (message: unknown) => {
    if (!live() || submitting || waiting) throw Error("Retired or busy");
    if (typeof message === "string") {
      if (message.startsWith("album:")) {
        if (!review || partial || requested || message.length > 52000)
          throw Error("Unexpected album");
        const items: Preview[] = JSON.parse(message.slice(6));
        if (
          !Array.isArray(items) ||
          !items.length ||
          items.length > (allowVideo ? MAX_ITEMS : 1) ||
          !items.every(
            (item) =>
              typeof item?.video === "boolean" &&
              (!item.video || allowVideo) &&
              (item.original === undefined ||
                typeof item.original === "boolean") &&
              (!item.original || (!item.video && allowVideo)) &&
              validThumb(item.thumb),
          )
        )
          throw Error("Invalid preview");
        waiting = true;
        let decided = false;
        review(items, (order) => {
          if (decided || !live()) return;
          if (!validOrder(order, items.length)) throw Error("Invalid order");
          decided = true;
          waiting = false;
          if (order.length) requested = { order: [...order], items, cursor: 0 };
          reply("choose:" + JSON.stringify(order));
        });
        return;
      }
      if (partial || message.length > 96) throw Error("Invalid header");
      const { id, size, format, index } = JSON.parse(message);
      const image = format === "jpg" || format === "png";
      if (
        index !== requested?.order[requested.cursor] ||
        (requested && requested.items[index].video === image)
      )
        throw Error("Unrequested item");
      if (
        id !== next ||
        !(
          format === "jpg" ||
          (allowVideo &&
            (format === "png" ||
              format === "mov" ||
              format === "mp4" ||
              format === "webm"))
        ) ||
        !Number.isSafeInteger(size) ||
        size <= 0 ||
        size > (image ? PHOTO_BYTES : VIDEO_BYTES)
      )
        throw Error("Invalid capture");
      partial = { data: new Uint8Array(size), format, offset: 0 };
      if (requested) progress?.(requested.cursor + 1, requested.order.length);
      reply("ready:" + id);
      return;
    }
    if (
      !partial ||
      !(message instanceof ArrayBuffer) ||
      message.byteLength !==
        Math.min(CHUNK, partial.data.length - partial.offset)
    )
      throw Error("Unexpected chunk");
    partial.data.set(new Uint8Array(message), partial.offset);
    partial.offset += message.byteLength;
    if (partial.offset < partial.data.length) {
      if (partial.offset % WINDOW === 0) reply("more:" + partial.offset);
      return;
    }
    const { data, format } = partial;
    partial = undefined;
    if (!matches(data, format)) throw Error("Wrong format");
    submitting = true;
    const id = next++;
    const ok = await accept(data, format, live);
    if (requested && (!ok || ++requested.cursor === requested.order.length)) {
      requested = undefined;
      if (live()) progress?.(0, 0);
    }
    if (live()) reply((ok ? "queued:" : "refused:") + id);
    submitting = false;
  };
}
