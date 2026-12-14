import { VIDEO_BYTES } from "../attachments/mediaRecording";
export const PHOTO_BYTES = 16 * 1024 * 1024;
export const CHUNK = 16384;
export const WINDOW = 16 * CHUNK;
export type Format = "jpg" | "mp4" | "webm";
export type AcceptCapture = (
  bytes: Uint8Array,
  format: Format,
  live: () => boolean,
) => Promise<boolean>;
export function matches(bytes: Uint8Array, format: Format) {
  if (format === "jpg")
    return (
      bytes[0] === 255 &&
      bytes[1] === 216 &&
      bytes[2] === 255 &&
      bytes[bytes.length - 2] === 255 &&
      bytes[bytes.length - 1] === 217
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
) {
  let next = 1;
  let partial:
    | { data: Uint8Array<ArrayBuffer>; format: Format; offset: number }
    | undefined;
  let submitting = false;
  return async (message: unknown) => {
    if (!live() || submitting) throw Error("Retired or busy");
    if (typeof message === "string") {
      if (partial || message.length > 96) throw Error("Invalid header");
      const { id, size, format } = JSON.parse(message);
      if (
        id !== next ||
        !(
          format === "jpg" ||
          (allowVideo && (format === "mp4" || format === "webm"))
        ) ||
        !Number.isSafeInteger(size) ||
        size <= 0 ||
        size > (format === "jpg" ? PHOTO_BYTES : VIDEO_BYTES)
      )
        throw Error("Invalid capture");
      partial = { data: new Uint8Array(size), format, offset: 0 };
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
    if (live()) reply((ok ? "queued:" : "refused:") + id);
    submitting = false;
  };
}
