// Decode a single user-provided crop through the camera's local decoder.
// No clipboard read, object URL, image navigation or remote QR service.
export async function readCodeImage(file: File, signal: AbortSignal) {
  if (!["image/png", "image/jpeg"].includes(file.type) || file.size > 4 * 1024 * 1024)
    return;
  const bitmap = await createImageBitmap(file).catch(() => undefined);
  if (!bitmap) return;
  const canvas = document.createElement("canvas");
  let image: ImageData;
  try {
    const { width, height } = bitmap;
    if (signal.aborted || Math.min(width, height) < 100 || Math.max(width, height) > 4096)
      return;
    const scale = Math.min(1, 1200 / Math.max(width, height));
    canvas.width = Math.round(width * scale);
    canvas.height = Math.round(height * scale);
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
    image = ctx.getImageData(0, 0, canvas.width, canvas.height);
  } finally {
    bitmap.close();
    canvas.width = canvas.height = 0;
  }
  const decoder = new Worker(new URL("./scan-worker.js", import.meta.url));
  try {
    return await new Promise<string | null>((resolve) => {
      const stop = () => resolve(null);
      signal.addEventListener("abort", stop, { once: true });
      decoder.onerror = stop;
      decoder.onmessage = ({ data }) => resolve(data);
      decoder.postMessage(image, [image.data.buffer]);
    });
  } finally {
    decoder.terminate();
  }
}

// Only capture during an explicit scan. One frame may be in flight at a time.
export function scanCode(dialog: HTMLDialogElement, t: Translate) {
  return new Promise<string | null>((resolve, reject) => {
    const video = dialog.querySelector("video")!;
    const retry = dialog.querySelector<HTMLButtonElement>("#retry-scan")!;
    const hint = dialog.querySelector<HTMLElement>("#camera-help")!;
    const finder = dialog.querySelector<HTMLElement>(".viewfinder")!;
    let stopped = false,
      timer: number | undefined,
      deadline: number | undefined,
      worker: Worker | undefined;
    function stop(code: string | null = null, failure?: string) {
      if (stopped) return;
      stopped = true;
      clearTimeout(timer);
      clearTimeout(deadline);
      worker?.terminate();
      (video.srcObject as MediaStream | null)
        ?.getTracks()
        .forEach((track) => track.stop());
      video.srcObject = null;
      document.removeEventListener("visibilitychange", visibility);
      window.removeEventListener("pagehide", hide);
      dialog.querySelector<HTMLButtonElement>("#stop-scan")!.onclick = dialog.oncancel = null;
      retry.onclick = null;
      retry.hidden = hint.hidden = true;
      finder.hidden = false;
      dialog.close();
      if (failure) reject(Error(failure));
      else resolve(code);
    }
    // Keep only the permission recovery sheet when switching to Settings.
    // A pending or live camera still belongs to the visible page.
    const hide = () => stop();
    function visibility() {
      if (document.hidden && retry.hidden) stop();
    }
    const failed = () =>
      stop(
        null,
        t("Could not start the scanner. Try again.", "无法启动扫码，请重试。"),
      );
    dialog.oncancel = hide;
    dialog.querySelector<HTMLButtonElement>("#stop-scan")!.onclick = hide;
    dialog.showModal();
    document.addEventListener("visibilitychange", visibility);
    window.addEventListener("pagehide", hide);
    async function start() {
      let stream: MediaStream;
      try {
        stream = await navigator.mediaDevices.getUserMedia({
          video: {
            facingMode: { ideal: "environment" },
            width: { ideal: 1280 },
          },
          audio: false,
        });
      } catch (error) {
        if (stopped) return;
        const name = error instanceof Error ? error.name : "";
        clearTimeout(deadline);
        finder.hidden = true;
        hint.dataset.access = name === "NotAllowedError" ? "blocked" : "unavailable";
        hint.textContent =
          name === "NotAllowedError"
            ? t(
                "Allow camera access in site or system settings. Return here and try again.",
                "请在网站或系统设置中允许使用相机，返回后重试。",
              )
            : name === "NotFoundError"
              ? t(
                  "No camera found. Connect a camera and retry.",
                  "未找到相机，请连接相机后重试。",
                )
              : name === "NotReadableError"
                ? t(
                    "Close other apps using the camera and retry.",
                    "请关闭占用相机的其他应用，再重试。",
                  )
                : t(
                    "Camera unavailable. Check browser support and try again.",
                    "无法使用相机，请检查浏览器是否支持扫码。",
                  );
        retry.hidden = hint.hidden = false;
        retry.focus();
        return;
      }
      if (stopped) {
        stream.getTracks().forEach((track) => track.stop());
        return;
      }
      video.srcObject = stream;
      await video.play();
      if (stopped) return;
      const canvas = document.createElement("canvas");
      const size = Math.min(720, video.videoWidth, video.videoHeight);
      canvas.width = canvas.height = size;
      const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
      const decoder = new Worker(new URL("./scan-worker.js", import.meta.url));
      worker = decoder;
      decoder.onerror = failed;
      function read() {
        if (stopped) return;
        try {
          const w = video.videoWidth,
            h = video.videoHeight,
            edge = Math.min(w, h);
          ctx.drawImage(
            video,
            (w - edge) / 2,
            (h - edge) / 2,
            edge,
            edge,
            0,
            0,
            size,
            size,
          );
          const image = ctx.getImageData(0, 0, size, size);
          decoder.postMessage({ data: image.data, width: size, height: size }, [
            image.data.buffer,
          ]);
        } catch {
          failed();
        }
      }
      decoder.onmessage = ({ data }: MessageEvent<string | null>) => {
        if (stopped) return;
        if (data) stop(data);
        else timer = setTimeout(read, 180);
      };
      read();
    }
    function attempt() {
      if (stopped || document.hidden) return;
      retry.hidden = hint.hidden = true;
      finder.hidden = false;
      deadline = setTimeout(
        () =>
          stop(
            null,
            t(
              "Scan timed out. Try again with a fresh code.",
              "扫码超时，请用新二维码重试。",
            ),
          ),
        60000,
      );
      start().catch(failed);
    }
    retry.onclick = attempt;
    attempt();
  });
}
