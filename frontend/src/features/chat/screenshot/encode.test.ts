import { expect, it, vi } from "vitest";

it("encodes the bitmap at original size and reports unavailable contexts and encoding failures", async () => {
  const worker = { onmessage: vi.fn(), postMessage: vi.fn() };
  const drawImage = vi.fn(),
    size = vi.fn(),
    blob = new Blob(["data"], { type: "image/png" });
  const convertToBlob = vi
    .fn()
    .mockResolvedValueOnce(blob)
    .mockRejectedValueOnce(Error("encode"));
  const getContext = vi
    .fn()
    .mockReturnValueOnce(null)
    .mockReturnValue({ drawImage });
  vi.stubGlobal("self", worker);
  vi.stubGlobal(
    "OffscreenCanvas",
    class {
      constructor(w: number, h: number) {
        size(w, h);
      }
      getContext = getContext;
      convertToBlob = convertToBlob;
    },
  );
  try {
    await import("./encode.worker");
    for (const result of [null, blob, null]) {
      const data = { width: 512, height: 288, close: vi.fn() };
      await worker.onmessage({ data });
      expect(worker.postMessage).toHaveBeenLastCalledWith(result);
      expect(size).toHaveBeenLastCalledWith(512, 288);
      if (result) {
        expect(drawImage).toHaveBeenCalledWith(data, 0, 0);
        expect(data.close).toHaveBeenCalledOnce();
        expect(convertToBlob).toHaveBeenCalledWith({ type: "image/png" });
      }
    }
    expect(worker.postMessage).toHaveBeenCalledTimes(3);
  } finally {
    vi.unstubAllGlobals();
  }
});
