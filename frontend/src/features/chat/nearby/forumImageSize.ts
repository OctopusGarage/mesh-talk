// Inspect raster dimensions before allocating pixels for a pasted or dropped file.
export function forumImageSize(bytes: Uint8Array): [number, number] | null {
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  if (bytes.length < 30) return null;
  const text = (start: number, length: number) =>
    String.fromCharCode(...bytes.subarray(start, start + length));
  if (
    view.getUint32(0) === 0x89504e47 &&
    view.getUint32(4) === 0x0d0a1a0a &&
    text(12, 4) === "IHDR"
  )
    return [view.getUint32(16), view.getUint32(20)];
  if (text(0, 4) === "RIFF" && text(8, 4) === "WEBP") {
    const type = text(12, 4);
    if (type === "VP8X") {
      if (bytes[20] & 2) return null;
      const le24 = (offset: number) =>
        bytes[offset] + bytes[offset + 1] * 256 + bytes[offset + 2] * 65536;
      return [1 + le24(24), 1 + le24(27)];
    }
    if (
      type === "VP8 " &&
      bytes[23] === 0x9d &&
      bytes[24] === 1 &&
      bytes[25] === 0x2a
    )
      return [
        view.getUint16(26, true) & 0x3fff,
        view.getUint16(28, true) & 0x3fff,
      ];
    if (type === "VP8L" && bytes[20] === 0x2f) {
      const bits = view.getUint32(21, true);
      return [1 + (bits & 0x3fff), 1 + ((bits >>> 14) & 0x3fff)];
    }
    return null;
  }
  if (view.getUint16(0) !== 0xffd8) return null;
  let offset = 2;
  while (offset + 3 < bytes.length && bytes[offset++] === 0xff) {
    while (offset < bytes.length && bytes[offset] === 0xff) offset++;
    if (offset + 3 >= bytes.length) return null;
    const marker = bytes[offset++];
    const length = view.getUint16(offset);
    if (
      length < 2 ||
      offset + length > bytes.length ||
      marker === 0xda ||
      marker === 0xd9
    )
      return null;
    if ([0xc0, 0xc1, 0xc2].includes(marker) && length >= 8)
      return [view.getUint16(offset + 5), view.getUint16(offset + 3)];
    offset += length;
  }
  return null;
}
