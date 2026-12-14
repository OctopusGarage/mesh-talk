// @vitest-environment jsdom
import { webcrypto } from "node:crypto";
import { afterEach, expect, it, vi } from "vitest";
import { forumImageSize } from "./forumImageSize";
import { maxImageBytes, prepareForumImage } from "./forumContent";

function raster(width: number, height: number) {
  const bytes = new Uint8Array(32);
  bytes.set([137, 80, 78, 71, 13, 10, 26, 10]);
  bytes.set([73, 72, 68, 82], 12);
  const view = new DataView(bytes.buffer);
  view.setUint32(16, width);
  view.setUint32(20, height);
  return Object.assign(new File([bytes], "image.png"), {
    arrayBuffer: async () => bytes.buffer,
  });
}
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("reads WebP dimension fields and rejects animated or unidentified WebP", () => {
  const bytes = new Uint8Array(32);
  const write = (offset: number, tag: string) =>
    bytes.set(new TextEncoder().encode(tag), offset);
  write(0, "RIFF");
  write(8, "WEBP");
  write(12, "VP8X");
  bytes.set([0xff, 1, 0, 0xff, 0, 0], 24);
  expect(forumImageSize(bytes)).toEqual([512, 256]);
  bytes[20] = 2;
  expect(forumImageSize(bytes)).toBeNull();
  write(12, "VP8 ");
  bytes.set([0x9d, 1, 0x2a, 0x10, 0x40, 0x20, 0x80], 23);
  expect(forumImageSize(bytes)).toEqual([16, 32]);
  write(12, "VP8L");
  bytes[20] = 0x2f;
  new DataView(bytes.buffer).setUint32(21, 9 + (19 << 14), true);
  expect(forumImageSize(bytes)).toEqual([10, 20]);
  bytes[20] = 0;
  expect(forumImageSize(bytes)).toBeNull();
});

it("skips JPEG metadata and padding, stopping at truncated or scan markers", () => {
  const bytes = new Uint8Array(32);
  bytes.set([
    255, 216, 255, 224, 0, 4, 0, 0, 255, 255, 194, 0, 8, 8, 0, 16, 0, 32,
  ]);
  expect(forumImageSize(bytes)).toEqual([32, 16]);
  bytes[10] = 218;
  expect(forumImageSize(bytes)).toBeNull();
  bytes.fill(255, 8);
  expect(forumImageSize(bytes)).toBeNull();
  bytes[8] = 0;
  expect(forumImageSize(bytes)).toBeNull();
});

it("rejects input size and dimension violations before allocating a bitmap", async () => {
  const decode = vi.fn();
  vi.stubGlobal("createImageBitmap", decode);
  for (const file of [
    new File([], "empty"),
    raster(8193, 1),
    raster(5000, 5000),
    raster(0, 1),
  ])
    await expect(prepareForumImage(file)).rejects.toThrow();
  expect(decode).not.toHaveBeenCalled();
});

it("downscales large JPEG output, hashes the accepted bytes, and releases decoded pixels on failure too", async () => {
  const close = vi.fn(),
    drawImage = vi.fn(),
    fillRect = vi.fn();
  vi.stubGlobal("crypto", webcrypto);
  vi.stubGlobal("createImageBitmap", async () => ({
    width: 2048,
    height: 1024,
    close,
  }));
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage,
    fillRect,
  } as unknown as CanvasRenderingContext2D);
  const raw = new Uint8Array([97, 98, 99]);
  const accepted = Object.assign(new Blob([raw], { type: "image/jpeg" }), {
    arrayBuffer: async () => raw.buffer,
  });
  const encode = vi
    .spyOn(HTMLCanvasElement.prototype, "toBlob")
    .mockImplementationOnce((cb) =>
      cb(new Blob([new Uint8Array(maxImageBytes + 1)], { type: "image/jpeg" })),
    )
    .mockImplementation((cb) => cb(accepted));
  await expect(prepareForumImage(raster(2048, 1024))).resolves.toEqual({
    bytes: 3,
    data: "YWJj",
    digest: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
  });
  expect(fillRect.mock.calls).toEqual([
    [0, 0, 1024, 512],
    [0, 0, 768, 384],
  ]);
  expect(close).toHaveBeenCalledOnce();
  encode.mockImplementation((cb) => cb(null));
  await expect(prepareForumImage(raster(2048, 1024))).rejects.toThrow("resize");
  expect(close).toHaveBeenCalledTimes(2);
});
