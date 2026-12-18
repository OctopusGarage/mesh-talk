import { VOICE_BYTES } from "./voiceMessage";

// A trailing ISO BMFF uuid box or EBML Void keeps the original playable media.
// Alignment is only a cheap read hint. Always verify the entire envelope.
const tag = new Uint8Array([
  0x54, 0x70, 0xd1, 0x13, 0xea, 0x03, 0x4a, 0x14, 0xa8, 0x7c, 0x70, 0x81, 0xdf,
  0x47, 0x44, 0x01,
]);
const alignment = 256;
export const CAPTION_LIMIT = 1024;
const maxBytes = CAPTION_LIMIT * 3;

export function captionFormat(name: string) {
  return name.endsWith(".m4a") ? "mp4" : name.endsWith(".webm") ? "webm" : null;
}
export function mayHaveCaption(size: number, mime: string) {
  return (
    (mime === "audio/mp4" || mime === "audio/webm") &&
    size > 0 &&
    size <= VOICE_BYTES &&
    size % alignment === 0
  );
}
export function captionSize(file: File, text: string) {
  const header = captionFormat(file.name) === "mp4" ? 8 : 3;
  return (
    Math.ceil(
      (file.size +
        header +
        tag.length +
        new TextEncoder().encode(text.trim()).length +
        4) /
        alignment,
    ) * alignment
  );
}
export function withVoiceCaption(file: File, audio: Uint8Array, text: string) {
  const kind = captionFormat(file.name);
  const payload = new TextEncoder().encode(text.trim());
  const total = captionSize(file, text);
  if (
    !kind ||
    !payload.length ||
    text.includes("\0") ||
    text.length > CAPTION_LIMIT ||
    total > VOICE_BYTES ||
    audio.length !== file.size ||
    audio.length < 8
  )
    throw Error("Invalid voice caption");
  const out = new Uint8Array(total);
  out.set(audio);
  const block = out.subarray(audio.length);
  const fields = new DataView(block.buffer, block.byteOffset, block.length);
  const header = kind === "mp4" ? 8 : 3;
  if (kind === "mp4") {
    fields.setUint32(0, block.length);
    block.set([0x75, 0x75, 0x69, 0x64], 4);
  } else {
    block[0] = 0xec;
    fields.setUint16(1, 0x4000 | (block.length - 3));
  }
  block.set(tag, header);
  block.set(payload, header + tag.length);
  fields.setUint16(block.length - 4, payload.length);
  fields.setUint16(block.length - 2, block.length);
  return out;
}
export function readVoiceCaption(buffer: ArrayBuffer, mime: string) {
  const size = buffer.byteLength;
  if (!mayHaveCaption(size, mime)) return "";
  const view = new DataView(buffer);
  const length = view.getUint16(size - 4);
  const box = view.getUint16(size - 2);
  const start = size - box;
  const header = mime === "audio/mp4" ? 8 : 3;
  const pad = box - header - tag.length - length - 4;
  if (
    start < 8 ||
    length === 0 ||
    length > maxBytes ||
    pad < 0 ||
    pad >= alignment
  )
    return "";
  if (
    header === 8
      ? view.getUint32(start) !== box ||
        view.getUint32(start + 4) !== 0x75756964
      : view.getUint8(start) !== 0xec ||
        view.getUint16(start + 1) !== (0x4000 | (box - 3))
  )
    return "";
  if (!tag.every((v, i) => view.getUint8(start + header + i) === v)) return "";
  if (new Uint8Array(buffer, size - 4 - pad, pad).some(Boolean)) return "";
  try {
    const text = new TextDecoder("utf-8", { fatal: true }).decode(
      new Uint8Array(buffer, start + header + tag.length, length),
    );
    return text.length <= CAPTION_LIMIT && !text.includes("\0")
      ? text.trim()
      : "";
  } catch {
    return "";
  }
}

// Scoped to the retained take. Never use the conversation draft as a caption.
export const captions = new WeakMap<
  File,
  { text: string; attached: boolean; edited: boolean }
>();

export function hasEditedCaption(file: File) {
  const caption = captions.get(file);
  return !!(caption?.edited && caption.text.trim());
}
