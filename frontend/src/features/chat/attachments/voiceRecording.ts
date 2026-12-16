import { recordClip } from "./mediaRecording";

import { VOICE_SECONDS, VOICE_BYTES } from "@/lib/voiceMessage";

const formats = [
  { mime: "audio/mp4", extension: "m4a" },
  { mime: "audio/webm;codecs=opus", extension: "webm" },
  { mime: "audio/ogg;codecs=opus", extension: "ogg" },
];

/** The caller owns cancellation, including while the OS permission prompt is open. */
export async function recordVoiceClip(
  signal: AbortSignal,
  onRecording: (stop: () => void, microphone: MediaStream) => void,
  onStopping?: () => void,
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

  let started = 0;
  let stopped: number | undefined;
  const file = await recordClip(
    signal,
    (stop, microphone) => {
      started = performance.now();
      onRecording(() => {
        stopped ??= performance.now();
        stop();
      }, microphone);
    },
    {
      onStopping,
      mime: format.mime,
      name: "voice-note." + format.extension,
      maxBytes: VOICE_BYTES,
      duration: VOICE_SECONDS * 1000,
      audioBitsPerSecond: 64_000,
    },
  );
  if (!file) return null;
  const seconds = Math.min(
    VOICE_SECONDS,
    Math.max(1, Math.round(((stopped ?? performance.now()) - started) / 1000)),
  );
  return new File([file], `voice-note-${seconds}s.${format.extension}`, {
    type: file.type,
  });
}
