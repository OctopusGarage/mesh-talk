// The site builder bundles the pinned jsQR decoder alongside this worker.
importScripts("./jsqr.js");
self.onmessage = ({ data: image }) => {
  const code = self.jsQR(image.data, image.width, image.height, {
    inversionAttempts: "dontInvert",
  });
  self.postMessage(code?.data ?? null);
};
