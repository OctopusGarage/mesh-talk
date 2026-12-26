declare function importScripts(...urls: string[]): void;
declare function jsQR(
  data: Uint8ClampedArray,
  width: number,
  height: number,
  options: { inversionAttempts: "dontInvert" },
): { data: string } | null;

// The site builder bundles the pinned jsQR decoder alongside this worker.
importScripts("./jsqr.js");
self.onmessage = ({ data: image }: MessageEvent<ImageData>) => {
  const code = jsQR(image.data, image.width, image.height, {
    inversionAttempts: "dontInvert",
  });
  self.postMessage(code?.data ?? null);
};
