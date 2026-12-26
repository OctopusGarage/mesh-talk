import { expect, it } from "vitest";
import {
  withVoiceCaption,
  readVoiceCaption,
  captionSize,
  mayHaveCaption,
} from "./voiceCaption";
import { VOICE_BYTES } from "./voiceMessage";
it.each([
  ["m4a", "audio/mp4"],
  ["webm", "audio/webm"],
])("keeps %s bytes and rejects damaged caption trailers", (ext, mime) => {
  const audio = new Uint8Array(2038).fill(7);
  const f = new File([audio], "voice-note-3s." + ext);
  const text = "明天一起吃饭？\nSounds good! 🎤";
  const bytes = withVoiceCaption(f, audio, text);
  expect(bytes.length).toBe(captionSize(f, text));
  expect(mayHaveCaption(bytes.length, mime)).toBe(true);
  expect(bytes.slice(0, audio.length)).toEqual(audio);
  expect(readVoiceCaption(bytes.buffer, mime)).toBe(text);
  expect(
    readVoiceCaption(
      bytes.buffer,
      mime === "audio/mp4" ? "audio/webm" : "audio/mp4",
    ),
  ).toBe("");
  for (const index of [
    audio.length,
    audio.length + 10,
    bytes.length - 1,
    bytes.length - 3,
  ]) {
    const damaged = bytes.slice();
    damaged[index] ^= 0xff;
    expect(readVoiceCaption(damaged.buffer, mime)).toBe("");
  }
  expect(readVoiceCaption(bytes.slice(0, -1).buffer, mime)).toBe("");
  expect(readVoiceCaption(new ArrayBuffer(256), mime)).toBe("");
  expect(() => withVoiceCaption(f, audio, " ")).toThrow();
  expect(() => withVoiceCaption(f, audio, "x".repeat(1025))).toThrow();
  expect(() => withVoiceCaption(f, audio, "a\0b")).toThrow();
  const full = new Uint8Array(VOICE_BYTES);
  expect(() =>
    withVoiceCaption(new File([full], f.name), full, text),
  ).toThrow();
});
