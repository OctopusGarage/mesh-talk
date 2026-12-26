import { marketplaceUrl } from "./marketplace";
import { STICKER_MEDIA_CAP } from "./stickerMedia";

export type StickerOrigin = { url: string; sha256: string; version: string };
const encoder = new TextEncoder();
const tag = "MeshTalkPackV1";
const join = (...parts: Uint8Array[]) => {
  const result = new Uint8Array(parts.reduce((n, p) => n + p.length, 0));
  let offset = 0;
  for (const part of parts) {
    result.set(part, offset);
    offset += part.length;
  }
  return result;
};
function u32(n: number, little = false) {
  const bytes = new Uint8Array(4);
  new DataView(bytes.buffer).setUint32(0, n, little);
  return bytes;
}
function crc32(data: Uint8Array) {
  let crc = -1;
  for (const byte of data) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit++)
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
  }
  return ~crc;
}
function metadata({ url, sha256, version }: StickerOrigin) {
  if (
    typeof url !== "string" ||
    url.length > 2048 ||
    marketplaceUrl(url) !== url ||
    typeof sha256 !== "string" ||
    !/^[a-f0-9]{64}$/.test(sha256) ||
    typeof version !== "string" ||
    version.length > 32 ||
    !/^\d+\.\d+\.\d+$/.test(version)
  )
    throw new Error("Invalid sticker source");
  return encoder.encode(tag + "\0" + JSON.stringify([url, sha256, version]));
}

// Format-native, removable metadata. Never change the sticker filename, pixels,
// animation frames or positional file manifest consumed by older clients.
export function attachOrigin(
  bytes: Uint8Array<ArrayBuffer>,
  mime: string,
  origin: StickerOrigin,
) {
  const payload = metadata(origin);
  let result: Uint8Array<ArrayBuffer>;
  switch (mime) {
    case "image/png": {
      if (
        bytes.length < 20 ||
        new TextDecoder().decode(bytes.subarray(-8, -4)) !== "IEND"
      )
        return bytes;
      const chunk = join(encoder.encode("tEXt"), payload);
      result = join(
        bytes.subarray(0, -12),
        u32(payload.length),
        chunk,
        u32(crc32(chunk)),
        bytes.subarray(-12),
      );
      break;
    }
    case "image/jpeg":
      result = join(
        bytes.subarray(0, 2),
        Uint8Array.of(255, 254),
        u32(payload.length + 2).subarray(2),
        payload,
        bytes.subarray(2),
      );
      break;
    case "image/gif": {
      if (bytes[bytes.length - 1] !== 59) return bytes;
      const blocks = [Uint8Array.of(33, 254)];
      for (let i = 0; i < payload.length; i += 255) {
        const block = payload.subarray(i, i + 255);
        blocks.push(Uint8Array.of(block.length), block);
      }
      result = join(
        bytes.subarray(0, -1),
        ...blocks,
        Uint8Array.of(0),
        bytes.subarray(-1),
      );
      break;
    }
    case "image/webp": {
      if (
        bytes.length < 12 ||
        new DataView(
          bytes.buffer,
          bytes.byteOffset,
          bytes.byteLength,
        ).getUint32(4, true) !==
          bytes.length - 8
      )
        return bytes;
      const chunk = join(
        encoder.encode("MTPK"),
        u32(payload.length, true),
        payload,
        new Uint8Array(payload.length % 2),
      );
      result = join(
        bytes.subarray(0, 4),
        u32(bytes.length - 8 + chunk.length, true),
        bytes.subarray(8),
        chunk,
      );
      break;
    }
    default:
      return bytes;
  }
  return result.length <= STICKER_MEDIA_CAP ? result : bytes;
}

export function sameBytes(a: Uint8Array, b: Uint8Array) {
  return a.length === b.length && a.every((v, i) => v === b[i]);
}

// Only recognize the exact framing we write. Malformed hints are ordinary
// artwork and cannot select a download target.
export function splitOrigin(
  bytes: Uint8Array<ArrayBuffer>,
  mime: string,
): { art: Uint8Array<ArrayBuffer>; origin?: StickerOrigin } {
  const plain = { art: bytes };
  if (bytes.length > STICKER_MEDIA_CAP) return plain;
  try {
    const jpeg = mime === "image/jpeg",
      gif = mime === "image/gif",
      webp = mime === "image/webp";
    const end = bytes.length - (gif ? 1 : webp ? 0 : 12);
    const start = jpeg ? 0 : Math.max(0, end - 2304);
    const tail = bytes.subarray(start, jpeg ? 2304 : end);
    const index = new TextDecoder("latin1")
      .decode(tail)
      .lastIndexOf(tag + "\0");
    if (index < 0) return plain;
    const at = start + index;
    const header = at - (gif ? 3 : jpeg ? 4 : 8);
    if (header < 0) return plain;
    let payload: Uint8Array, art: Uint8Array<ArrayBuffer>;
    if (gif) {
      const blocks = [];
      let pos = at - 1;
      while (pos < end && bytes[pos]) {
        const length = bytes[pos++];
        blocks.push(bytes.subarray(pos, pos + length));
        pos += length;
      }
      payload = join(...blocks);
      art = join(bytes.subarray(0, header), bytes.subarray(end));
    } else if (jpeg) {
      const length = bytes[4] * 256 + bytes[5] - 2;
      if (at !== 6 || length > 2304) return plain;
      payload = bytes.subarray(at, at + length);
      art = join(bytes.subarray(0, 2), bytes.subarray(at + length));
    } else if (webp) {
      payload = bytes.subarray(
        at,
        bytes[bytes.length - 1] === 0 ? -1 : undefined,
      );
      art = join(
        bytes.subarray(0, 4),
        u32(header - 8, true),
        bytes.subarray(8, header),
      );
    } else {
      payload = bytes.subarray(at, end - 4);
      art = join(bytes.subarray(0, header), bytes.subarray(end));
    }
    const [url, sha256, version] = JSON.parse(
      new TextDecoder().decode(payload.subarray(tag.length + 1)),
    );
    const origin = { url, sha256, version };
    if (sameBytes(bytes, attachOrigin(art, mime, origin)))
      return { art, origin };
  } catch {
    /* Untrusted image metadata. */
  }
  return plain;
}
