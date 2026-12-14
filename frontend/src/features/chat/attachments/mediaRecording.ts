export const VIDEO_SECONDS = 60;
export const VIDEO_BYTES = 48 * 1024 * 1024;

const videoFormats = [
  { mime: "video/mp4;codecs=avc1.42E01F,mp4a.40.2", extension: "mp4" },
  { mime: "video/mp4", extension: "mp4" },
  { mime: "video/webm;codecs=vp8,opus", extension: "webm" },
  { mime: "video/webm", extension: "webm" },
];

export function videoFormat() {
  return typeof MediaRecorder !== "undefined" &&
    typeof MediaRecorder.isTypeSupported === "function"
    ? videoFormats.find(({ mime }) => MediaRecorder.isTypeSupported(mime))
    : undefined;
}

interface ClipOptions {
  mime: string;
  name: string;
  maxBytes: number;
  duration: number;
  audioBitsPerSecond: number;
  camera?: MediaStreamTrack;
  phone?: boolean;
}

// Resolve at Record time, after camera permission. Never silently record a
// distant computer microphone for an iPhone video source.
async function matchingAudio(camera: MediaStreamTrack, signal: AbortSignal) {
  const group = camera.getSettings?.().groupId;
  const iphone = /iphone|continuity/i.test(camera.label);
  if (!group && !iphone) return;
  const devices = () => navigator.mediaDevices.enumerateDevices();
  let list = await devices();
  if (
    iphone &&
    !signal.aborted &&
    !list.some((d) => d.kind === "audioinput" && d.label)
  ) {
    const permission = await navigator.mediaDevices.getUserMedia({
      audio: true,
    });
    try {
      list = await devices();
    } finally {
      permission.getTracks().forEach((t) => t.stop());
    }
  }
  const inputs = list.filter(
    (d) => d.kind === "audioinput" && d.deviceId && d.deviceId !== "default",
  );
  const matches = inputs.filter((d) => group && group === d.groupId);
  const phones = inputs.filter((d) => /iphone|continuity/i.test(d.label));
  const mic =
    matches.length === 1
      ? matches[0]
      : iphone && phones.length === 1
        ? phones[0]
        : undefined;
  if (mic) return { deviceId: { exact: mic.deviceId } };
  if (iphone)
    throw new DOMException("Select the iPhone microphone", "NotFoundError");
}
export function recordCameraClip(
  camera: MediaStreamTrack,
  signal: AbortSignal,
  onRecording: (stop: () => void) => void,
  phone = false,
) {
  const format = videoFormat();
  if (!format)
    throw new DOMException("No recording format", "NotSupportedError");
  return recordClip(signal, onRecording, {
    camera,
    phone,
    mime: format.mime,
    name: "video-" + Date.now() + "." + format.extension,
    maxBytes: VIDEO_BYTES,
    duration: VIDEO_SECONDS * 1000,
    audioBitsPerSecond: 96_000,
  });
}

// The dialog owns the preview track. This operation owns only the microphone,
// recorder, and bounded in-memory chunks until review or cancellation.
export async function recordClip(
  signal: AbortSignal,
  onRecording: (stop: () => void) => void,
  options: ClipOptions,
): Promise<File | null> {
  if (signal.aborted) return null;
  const camera = options.camera;
  const audio =
    camera &&
    !options.phone &&
    (camera.getSettings?.().groupId || /iphone|continuity/i.test(camera.label))
      ? await matchingAudio(camera, signal)
      : undefined;
  if (signal.aborted) return null;
  const microphone = await navigator.mediaDevices.getUserMedia({
    audio: audio ?? true,
  });
  const tracks = microphone.getTracks();
  const release = () => tracks.forEach((track) => track.stop());
  if (signal.aborted) {
    release();
    return null;
  }
  let recorder: MediaRecorder;
  try {
    const stream = options.camera
      ? new MediaStream([options.camera, ...tracks])
      : microphone;
    if (
      options.camera &&
      (!microphone.getAudioTracks().length ||
        options.camera.readyState === "ended" ||
        tracks.some((t) => t.readyState === "ended"))
    )
      throw new DOMException("Device disconnected", "NotReadableError");
    recorder = new MediaRecorder(stream, {
      mimeType: options.mime,
      audioBitsPerSecond: options.audioBitsPerSecond,
      ...(options.camera ? { videoBitsPerSecond: 2_500_000 } : {}),
    });
  } catch (error) {
    release();
    throw error;
  }
  return new Promise<File | null>((resolve, reject) => {
    const chunks: Blob[] = [];
    let size = 0,
      closed = false,
      stopping = false;
    let deadline: ReturnType<typeof setTimeout> | undefined;
    function finish(error?: unknown) {
      if (closed) return;
      closed = true;
      clearTimeout(deadline);
      signal.removeEventListener("abort", cancel);
      for (const track of tracks) track.removeEventListener?.("ended", failed);
      if (!stopping && recorder.state !== "inactive") {
        try {
          recorder.stop();
        } catch {
          /* Always release owned tracks below. */
        }
      }
      release();
      if (error) reject(error);
      else
        resolve(
          !signal.aborted && size && stopping
            ? new File(chunks, options.name, {
                type: options.camera
                  ? options.mime.split(";")[0]
                  : options.mime,
              })
            : null,
        );
      chunks.length = 0;
    }
    function cancel() {
      finish();
    }
    function failed() {
      finish(new DOMException("Recording failed", "NotReadableError"));
    }
    function stop() {
      if (closed || stopping) return;
      if (recorder.state === "inactive") {
        finish();
        return;
      }
      stopping = true;
      clearTimeout(deadline);
      deadline = setTimeout(failed, 5000);
      try {
        recorder.stop();
      } catch (error) {
        finish(error);
      }
    }
    recorder.addEventListener("dataavailable", (event) => {
      if (closed || !event.data.size) return;
      size += event.data.size;
      if (size > options.maxBytes) {
        finish(new DOMException("Recording too large", "QuotaExceededError"));
        return;
      }
      chunks.push(event.data);
    });
    recorder.addEventListener("stop", () => finish());
    recorder.addEventListener("error", failed);
    signal.addEventListener("abort", cancel, { once: true });
    for (const track of tracks)
      track.addEventListener?.("ended", failed, { once: true });
    try {
      recorder.start(250);
      if (closed) return;
      deadline = setTimeout(stop, options.duration);
      onRecording(stop);
    } catch (error) {
      finish(error);
    }
  });
}
