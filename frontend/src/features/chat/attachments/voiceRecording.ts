import { recordClip } from "./mediaRecording";

const MAX_DURATION_MS = 30_000;
const MAX_BYTES = 2 * 1024 * 1024;

const formats = [
  { mime: "audio/mp4", extension: "m4a" },
  { mime: "audio/webm;codecs=opus", extension: "webm" },
  { mime: "audio/ogg;codecs=opus", extension: "ogg" },
];

/** The caller owns cancellation, including while the OS permission prompt is open. */
export async function recordVoiceClip(
  signal: AbortSignal,
  onRecording: (stop: () => void) => void,
): Promise<File | null> {
  if (signal.aborted) return null;
  const format =
    typeof MediaRecorder !== "undefined" &&
    formats.find(({ mime }) => MediaRecorder.isTypeSupported(mime));
  if (!format || !navigator.mediaDevices?.getUserMedia)
    throw new DOMException(
      "Audio recording is unavailable",
      "NotSupportedError",
    );

  return recordClip(signal, onRecording, {
    mime: format.mime,
    name: "voice-note." + format.extension,
    maxBytes: MAX_BYTES,
    duration: MAX_DURATION_MS,
    audioBitsPerSecond: 64_000,
  });
}
