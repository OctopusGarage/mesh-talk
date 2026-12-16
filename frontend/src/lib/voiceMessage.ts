export const VOICE_SECONDS = 60;
export const VOICE_BYTES = 2 * 1024 * 1024;
type Attachment = { name: string; size: number; media: boolean; mime: string };

export function voiceMessage(file: Attachment) {
  if (!file.media || file.size > VOICE_BYTES) return null;
  const match = /^voice-note-([1-9]\d?)s\.(m4a|webm|ogg)$/.exec(file.name);
  if (!match || Number(match[1]) > VOICE_SECONDS) return null;
  const mime = match[2] === "m4a" ? "audio/mp4" : "audio/" + match[2];
  // Optimistic rows have only a staged basename until history returns.
  if (file.mime && file.mime !== mime) return null;
  return { seconds: Number(match[1]), mime };
}

// Old recordings have no duration or media intent. Only summarize them.
export function legacyVoice(file: Attachment) {
  return (
    !file.media &&
    file.size <= VOICE_BYTES &&
    /^voice-note\.(m4a|webm|ogg)$/.test(file.name)
  );
}
