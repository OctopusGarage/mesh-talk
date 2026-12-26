import { encode, type Task } from "./storage-codec.js";
self.onmessage = async ({ data }: MessageEvent<Task>) => {
  try {
    self.postMessage({ value: await encode(data) });
  } catch {
    self.postMessage({ failed: true });
  }
};
