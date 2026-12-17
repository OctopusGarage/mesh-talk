// Only capture during an explicit scan. One frame may be in flight at a time.
export function scanCode(dialog: HTMLDialogElement, t: Translate) {
  return new Promise<string | null>((resolve, reject) => {
    const video = dialog.querySelector("video")!;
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
      document.removeEventListener("visibilitychange", hide);
      window.removeEventListener("pagehide", hide);
      dialog.querySelector("button")!.onclick = dialog.oncancel = null;
      dialog.close();
      if (failure) reject(Error(failure));
      else resolve(code);
    }
    const hide = () => stop();
    const failed = () =>
      stop(
        null,
        t(
          "Camera unavailable. Allow camera access and try again.",
          "无法打开相机，请允许相机访问后重试。",
        ),
      );
    dialog.oncancel = hide;
    dialog.querySelector("button")!.onclick = hide;
    dialog.showModal();
    document.addEventListener("visibilitychange", hide);
    window.addEventListener("pagehide", hide);
    async function start() {
      const stream = await navigator.mediaDevices.getUserMedia({
        video: { facingMode: { ideal: "environment" }, width: { ideal: 1280 } },
        audio: false,
      });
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
  });
}
